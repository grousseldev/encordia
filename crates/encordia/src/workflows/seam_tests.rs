//! The Workflow seam (spec #97): the real router over a real writer thread
//! and a temporary Archive, driven through plain HTTP (`oneshot`). The
//! templates and skills of the tests live in a temporary repository
//! declared as a project. The Sources are fake programs
//! (`fixtures/workflow/fake-*.sh`, behind a wrapper the test writes) that
//! check their arguments and write synthetic session files under a
//! temporary home the real watch indexes; a program that is not faked does
//! not exist, so its steps fail at once.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::SubsecRound;
use clap::ValueEnum;
use encordia_core::source::SourceAdapter;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};
use tower::ServiceExt;

use crate::api::{self, AppState};
use crate::git::Git;
use crate::terminal::{TerminalConfig, Terminals};
use crate::triggers::{Clock, Triggers};
use crate::workflows::{DEFAULT_MAX_PARALLEL_ITEMS, WorkflowConfig, Workflows};
use crate::{Source, archive, watch as source_watch, writer};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const PORT: u16 = 4317;

/// A template with two steps: `spec` on oh-my-pi with a skill, then
/// `tickets` on Claude Code, gated.
const TWO_STEPS: &str = "\
version: 1
description: Spec, then tickets
steps:
  - id: spec
    source: omp
    model: m1
    effort: high
    interactive: false
    prompt: Write the spec.
    skills: [tdd]
  - id: tickets
    source: claude-code
    model: m2
    effort: low
    interactive: false
    prompt: Split it.
    needs: [spec]
    gate: true
";

/// One autonomous step named `id`, with `extra` lines after its prompt.
fn step(id: &str, extra: &str) -> String {
    let extra: String = extra.lines().map(|line| format!("    {line}\n")).collect();
    format!(
        "  - id: {id}\n    source: omp\n    model: m\n    effort: low\n    interactive: false\n    prompt: do {id}\n{extra}"
    )
}

fn template_of(steps: &[String]) -> String {
    format!("version: 1\nsteps:\n{}", steps.concat())
}

/// A program that is not faked: it exists nowhere.
const MISSING_PROGRAM: &str = "/nonexistent/program";

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/workflow")
        .join(name)
}

/// A wrapper script in `dir` that runs the fake Source `fixture_name` with
/// `root` as the Source's session directory (how a fake learns where to
/// write its session files), `state` as the directory of the Source's
/// runtime state files (only the interactive fakes write one) and `pids`
/// as the directory where a hanging fake records its pid.
///
/// The wrapper is a Perl script, not a shell script: a shell resets an
/// inherited `PWD` that is not its real directory before running anything,
/// so only a program that is not a shell sees the `PWD` the engine gave the
/// process. It appends that value, one line per start, to
/// `<dir>/<program>.pwd` (see [`Setup::pwd_of_starts`]).
fn write_fake(
    dir: &Path,
    program: &str,
    fixture_name: &str,
    (root, state, pids): (&Path, &Path, &Path),
) -> String {
    let path = dir.join(program);
    let script = format!(
        "#!/usr/bin/perl\n\
         open(my $log, '>>', '{log}') or die $!;\n\
         print {{$log}} defined $ENV{{PWD}} ? \"$ENV{{PWD}}\\n\" : \"\\n\";\n\
         close($log);\n\
         $ENV{{FAKE_ROOT}} = '{}';\n\
         $ENV{{FAKE_STATE}} = '{}';\n\
         $ENV{{FAKE_PIDS}} = '{}';\n\
         exec('/bin/sh', '{}', @ARGV) or die $!;\n",
        root.display(),
        state.display(),
        pids.display(),
        fixture(fixture_name).display(),
        log = dir.join(format!("{program}.pwd")).display(),
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_str().unwrap().to_string()
}

/// What indexes the fakes' session files into the Archive. The real
/// file-system watcher takes a second or so to start on macOS (and its
/// debounce adds one more per batch), which, over hundreds of tests,
/// dominates the run: by default a thread asks the writer to re-index the
/// roots every [`POLL`], the same [`WriterRequest::Batch`] the watcher
/// sends, without the file-system part. A few tests use the real watcher.
struct Watch {
    _watching: Option<source_watch::Watching>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// How often the polling stand-in of the watcher asks for an index.
const POLL: Duration = Duration::from_millis(100);

impl Watch {
    /// Watches `adapters`' roots under `home`: the real watcher when
    /// `real` is set, else the polling stand-in. Returns it with the
    /// Sources watched, for the writer thread.
    fn start(
        real: bool,
        adapters: &[&'static (dyn SourceAdapter + Sync)],
        home: &Path,
        requests: &std::sync::mpsc::Sender<writer::WriterRequest>,
    ) -> (Watch, Vec<source_watch::WatchedSource>) {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let dirs = encordia_core::source::UserDirs::at_home(home);
        if real {
            let (watching, watched) =
                source_watch::start_watching(adapters, &dirs, requests.clone()).unwrap();
            return (
                Watch {
                    _watching: Some(watching),
                    stop,
                },
                watched,
            );
        }
        let watched: Vec<source_watch::WatchedSource> = adapters
            .iter()
            .map(|adapter| {
                source_watch::WatchedSource::resolve(*adapter, adapter.default_root(&dirs)).unwrap()
            })
            .collect();
        let roots: Vec<PathBuf> = watched
            .iter()
            .flat_map(source_watch::WatchedSource::paths)
            .collect();
        let requests = requests.clone();
        let flag = std::sync::Arc::clone(&stop);
        std::thread::spawn(move || {
            while !flag.load(std::sync::atomic::Ordering::Relaxed) {
                if requests
                    .send(writer::WriterRequest::Batch(roots.clone()))
                    .is_err()
                {
                    break;
                }
                std::thread::sleep(POLL);
            }
        });
        (
            Watch {
                _watching: None,
                stop,
            },
            watched,
        )
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// A declared project on a fresh repository, its Archive and its router.
struct Setup {
    _temp: tempfile::TempDir,
    db_path: PathBuf,
    repo: PathBuf,
    project_id: i64,
    router: Router,
    /// The router's state, for what a test calls without HTTP.
    state: AppState,
    /// Sending `true` is `serve`'s shutdown signal; kept alive otherwise,
    /// as an SSE stream ends when its shutdown sender is gone.
    shutdown: watch::Sender<bool>,
    /// The task running [`api::serve`]: it ends once the signal was
    /// handled and every Workflow stopped.
    serving: tokio::task::JoinHandle<std::io::Result<()>>,
    /// The directory `serve`'s `git` is looked up in.
    git_bin: PathBuf,
    /// The directory item worktrees are created under.
    worktrees: PathBuf,
    /// The directory Workflow worktrees are created under.
    workflow_worktrees: PathBuf,
    /// Kept alive: the watch indexes the fakes' session files.
    _watcher: Watch,
    /// Where hanging fakes record their pids.
    pids: PathBuf,
    /// The handle the router's state holds: tests type into a step
    /// Terminal through it.
    terminals: Terminals,
    /// The engine's handle: a test shuts the engine down alone through it.
    workflows: Workflows,
    /// Kept alive: the trigger manager launches the Workflows of the armed
    /// triggers.
    _triggers: Triggers,
}

impl Setup {
    /// No Source program exists: a step that starts fails at once.
    async fn new() -> Setup {
        Setup::with_fakes(false, false).await
    }

    /// All three Sources are fake programs.
    async fn faked() -> Setup {
        Setup::with_fakes(true, true).await
    }

    /// Claude Code and oh-my-pi are fake programs when `claude` / `omp`
    /// is set, and missing otherwise; OpenCode is a fake program as soon as
    /// either is.
    async fn with_fakes(claude: bool, omp: bool) -> Setup {
        Setup::start(
            (claude, omp, claude || omp),
            Source::value_variants(),
            |_, _| {},
        )
        .await
    }

    /// Claude Code and oh-my-pi are fake programs, `opencode` exists nowhere.
    async fn without_opencode() -> Setup {
        Setup::start((true, true, false), Source::value_variants(), |_, _| {}).await
    }

    /// All three Sources are fake programs, but `serve` indexes and watches
    /// only `indexed` (its `--source`).
    async fn indexing(indexed: &[Source]) -> Setup {
        Setup::start((true, true, true), indexed, |_, _| {}).await
    }

    /// All three Sources are fake programs and `seed` writes to the Archive,
    /// the declared project's id at hand, before the engine starts: what a
    /// previous `serve` left behind.
    async fn faked_after(seed: impl FnOnce(&mut rusqlite::Connection, i64)) -> Setup {
        Setup::start((true, true, true), Source::value_variants(), seed).await
    }

    /// `fakes` says which of Claude Code, oh-my-pi and OpenCode are fake
    /// programs (the others exist nowhere).
    async fn start(
        fakes: (bool, bool, bool),
        indexed: &[Source],
        seed: impl FnOnce(&mut rusqlite::Connection, i64),
    ) -> Setup {
        Setup::start_with(
            fakes,
            indexed,
            seed,
            Duration::from_millis(300),
            false,
            DEFAULT_MAX_PARALLEL_ITEMS,
        )
        .await
    }

    /// All three Sources are fake programs and the Sources are watched by
    /// the real file-system watcher ([`source_watch::start_watching`]), as
    /// `serve` does: what a test of the watch itself needs.
    async fn faked_watched() -> Setup {
        Setup::start_with(
            (true, true, true),
            Source::value_variants(),
            |_, _| {},
            Duration::from_millis(300),
            true,
            DEFAULT_MAX_PARALLEL_ITEMS,
        )
        .await
    }

    /// Like [`Setup::start`], with the grace a Stop gives a process to end
    /// on `SIGTERM` before `SIGKILL`: a test that must hold a Stop open
    /// gives it a grace it never reaches and ends the process itself.
    async fn start_graced(kill_grace: Duration) -> Setup {
        Setup::start_with(
            (true, true, true),
            Source::value_variants(),
            |_, _| {},
            kill_grace,
            false,
            DEFAULT_MAX_PARALLEL_ITEMS,
        )
        .await
    }

    /// All three Sources are fake programs and at most `max_parallel_items`
    /// items of parallel steps are active at once (`serve
    /// --max-parallel-items`).
    async fn faked_limited(max_parallel_items: usize) -> Setup {
        Setup::start_with(
            (true, true, true),
            Source::value_variants(),
            |_, _| {},
            Duration::from_millis(300),
            false,
            max_parallel_items,
        )
        .await
    }

    async fn start_with(
        fakes: (bool, bool, bool),
        indexed: &[Source],
        seed: impl FnOnce(&mut rusqlite::Connection, i64),
        kill_grace: Duration,
        real_watch: bool,
        max_parallel_items: usize,
    ) -> Setup {
        Setup::start_clocked(
            fakes,
            indexed,
            seed,
            (kill_grace, real_watch, max_parallel_items),
            Clock::system(),
        )
        .await
    }

    /// All three Sources are fake programs and the trigger manager reads the
    /// time from `clock`.
    async fn faked_at(clock: Clock) -> Setup {
        Setup::start_clocked(
            (true, true, true),
            Source::value_variants(),
            |_, _| {},
            (
                Duration::from_millis(300),
                false,
                DEFAULT_MAX_PARALLEL_ITEMS,
            ),
            clock,
        )
        .await
    }

    async fn start_clocked(
        fakes: (bool, bool, bool),
        indexed: &[Source],
        seed: impl FnOnce(&mut rusqlite::Connection, i64),
        config: (Duration, bool, usize),
        clock: Clock,
    ) -> Setup {
        let temp = tempfile::TempDir::new().unwrap();
        Setup::start_in(temp, fakes, indexed, seed, config, clock).await
    }

    /// Stops `serve` and starts it again on the same directory: the
    /// repository, the Archive and the fake Sources stay, every thread
    /// starts over. All three Sources are fake programs.
    async fn restarted(self) -> Setup {
        self.restarted_with(|_, _| {}).await
    }

    /// [`Self::restarted`], with `seed` writing in the Archive while `serve`
    /// is off: nothing of the stopped `serve` can react to what it writes.
    async fn restarted_with(mut self, seed: impl FnOnce(&mut rusqlite::Connection, i64)) -> Setup {
        self.shutdown.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(10), &mut self.serving)
            .await
            .expect("serve did not stop")
            .unwrap()
            .unwrap();
        let temp = self.into_directory();
        Setup::start_in(
            temp,
            (true, true, true),
            Source::value_variants(),
            seed,
            (
                Duration::from_millis(300),
                false,
                DEFAULT_MAX_PARALLEL_ITEMS,
            ),
            Clock::system(),
        )
        .await
    }

    /// The directory the setup lives in; every thread it started is dropped.
    fn into_directory(self) -> tempfile::TempDir {
        self._temp
    }

    async fn start_in(
        temp: tempfile::TempDir,
        (claude, omp, opencode): (bool, bool, bool),
        indexed: &[Source],
        seed: impl FnOnce(&mut rusqlite::Connection, i64),
        (kill_grace, real_watch, max_parallel_items): (Duration, bool, usize),
        clock: Clock,
    ) -> Setup {
        let db_path = temp.path().join("archive.db");
        // Physical, as declaring resolves symlinks (macOS's temp dir has one).
        let temp_root = std::fs::canonicalize(temp.path()).unwrap();
        let repo = temp_root.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let home = temp_root.join("home");
        let claude_root = home.join(".claude").join("projects");
        let omp_root = home.join(".omp").join("agent").join("sessions");
        std::fs::create_dir_all(&claude_root).unwrap();
        std::fs::create_dir_all(&omp_root).unwrap();
        let bin = temp_root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        // The only directory `serve`'s `git` is looked up in: a link to the
        // developer's real `git`, which a test removes to take it off the PATH.
        let git_bin = temp_root.join("git-bin");
        std::fs::create_dir_all(&git_bin).unwrap();
        if let Some(real_git) = crate::terminal::find_program("git", std::env::var_os("PATH")) {
            // Already there when serve restarts.
            let _ = std::fs::remove_file(git_bin.join("git"));
            std::os::unix::fs::symlink(real_git, git_bin.join("git")).unwrap();
        }
        let pids = temp_root.join("pids");
        let claude_state = home.join(".claude").join("sessions");
        let omp_state = home.join(".omp").join("agent").join("terminal-sessions");
        std::fs::create_dir_all(&claude_state).unwrap();
        std::fs::create_dir_all(&omp_state).unwrap();
        // Each Source's program: the fake, or one that exists nowhere. The
        // Workflow engine runs the print-mode fake, a step Terminal the
        // interactive one.
        let program = |faked: bool, name: &str, print: &str, tui: &str, dirs: (&Path, &Path)| {
            if faked {
                let print = write_fake(&bin, name, print, (dirs.0, dirs.1, &pids));
                let tui = write_fake(&bin, &format!("{name}-tui"), tui, (dirs.0, dirs.1, &pids));
                (print, tui)
            } else {
                (MISSING_PROGRAM.to_string(), MISSING_PROGRAM.to_string())
            }
        };
        let (claude_program, claude_tui) = program(
            claude,
            "claude",
            "fake-claude.sh",
            "fake-claude-tui.sh",
            (&claude_root, &claude_state),
        );
        let (omp_program, omp_tui) = program(
            omp,
            "omp",
            "fake-omp.sh",
            "fake-omp-tui.sh",
            (&omp_root, &omp_state),
        );
        let opencode_root = home.join(".local").join("share").join("opencode");
        // The Workflow engine runs the `run` fake, a step Terminal the
        // `mini` one.
        let (opencode_program, opencode_tui) = if opencode {
            let dirs = (
                opencode_root.as_path(),
                opencode_root.as_path(),
                pids.as_path(),
            );
            (
                write_fake(&bin, "opencode", "fake-opencode.sh", dirs),
                write_fake(&bin, "opencode-tui", "fake-opencode-tui.sh", dirs),
            )
        } else {
            (MISSING_PROGRAM.to_string(), MISSING_PROGRAM.to_string())
        };
        // The Workflow engine runs the print-mode fake, a step Terminal the
        // interactive one.
        let (copilot_program, copilot_tui) = if opencode {
            let root = home.join(".copilot").join("session-state");
            let dirs = (root.as_path(), root.as_path(), pids.as_path());
            (
                write_fake(&bin, "copilot", "fake-copilot.sh", dirs),
                write_fake(&bin, "copilot-tui", "fake-copilot-tui.sh", dirs),
            )
        } else {
            (MISSING_PROGRAM.to_string(), MISSING_PROGRAM.to_string())
        };
        let worktrees = temp_root.join("worktrees");
        let workflow_worktrees = temp_root.join("workflow-worktrees");
        let config = WorkflowConfig {
            claude_program,
            omp_program,
            opencode_program,
            copilot_program,
            index_delay: Duration::from_millis(500),
            kill_grace,
            git: Git::new(Some(git_bin.clone().into_os_string())),
            worktree_root: worktrees.clone(),
            max_parallel_items,
            include_cache_root: temp_root.join("includes"),
        };
        let terminal_config = TerminalConfig {
            claude_program: claude_tui,
            omp_program: omp_tui,
            opencode_program: opencode_tui,
            copilot_program: copilot_tui,
            claude_state_dir: claude_state,
            omp_state_dir: omp_state,
            poll_interval: Duration::from_millis(50),
        };

        let mut conn = archive::open(&db_path).unwrap();
        let project_id = archive::declare_project(&mut conn, &repo).unwrap().id;
        seed(&mut conn, project_id);

        let (request_tx, request_rx) = std::sync::mpsc::channel();
        let (events_tx, events_rx) = std::sync::mpsc::channel();
        let adapters: Vec<_> = indexed.iter().map(|source| source.adapter()).collect();
        let (watcher, watched) = Watch::start(real_watch, &adapters, &home, &request_tx);
        writer::spawn(conn, Vec::new(), watched, request_rx, events_tx);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (step_events_tx, step_events_rx) = std::sync::mpsc::channel();
        let terminals = Terminals::start(terminal_config, request_tx.clone(), step_events_tx);
        let workflows = Workflows::start(
            config,
            db_path.clone(),
            request_tx.clone(),
            terminals.clone(),
            step_events_rx,
        );
        // What `serve` does with the writer's events: the engine follows the
        // Agent turn the Session changes carry.
        let (turns_tx, turns_rx) = std::sync::mpsc::channel();
        workflows.follow_agent_turns(turns_rx);
        std::thread::spawn(move || {
            for event in events_rx {
                if let writer::WriterEvent::SessionChange(change) = event {
                    let _ = turns_tx.send(change);
                }
            }
        });
        let subscription_changes = broadcast::channel(16).0;
        let state = AppState {
            db_path: std::sync::Arc::new(db_path.clone()),
            prices: std::sync::Arc::default(),
            changes: broadcast::channel(16).0,
            shutdown: shutdown_rx,
            writer: request_tx.clone(),
            token: std::sync::Arc::new(TOKEN.to_string()),
            port: PORT,
            terminals: terminals.clone(),
            workflows: workflows.clone(),
            sources: std::sync::Arc::new(indexed.to_vec()),
            session_worktree_root: std::sync::Arc::new(temp_root.join("session-worktrees")),
            workflow_worktree_root: std::sync::Arc::new(workflow_worktrees.clone()),
            subscription_changes: subscription_changes.clone(),
            subscriptions: crate::subscription::Subscriptions::start(
                crate::subscription::SubscriptionConfig::unavailable(),
                &db_path,
                &[],
                subscription_changes,
            ),
            trigger_changes: tokio::sync::broadcast::channel(16).0,
            trigger_manager: crate::triggers::TriggerHandle::default(),
            include_cache_root: std::sync::Arc::new(temp_root.join("includes")),
        };
        let triggers = Triggers::start(
            state.launch_context(),
            state.trigger_changes.clone(),
            state.writer.clone(),
            clock,
            &state.trigger_manager,
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let serving = tokio::spawn(api::serve(listener, state.clone()));
        let router = api::router(state.clone());
        // The engine stops the Workflows left in progress before it reads its
        // first request: a request answered means that sweep is over, so a
        // test that seeds the Archive next is never swept as one left behind.
        let started = workflows.stop(0).await.unwrap();
        assert_eq!(started, crate::workflows::StopOutcome::NotRunning);

        let setup = Setup {
            _temp: temp,
            db_path,
            repo,
            project_id,
            git_bin,
            worktrees,
            router,
            state,
            workflow_worktrees,
            shutdown: shutdown_tx,
            serving,
            _watcher: watcher,
            pids,
            terminals,
            workflows,
            _triggers: triggers,
        };
        setup.write_skill("tdd");
        setup
    }

    fn write_template(&self, name: &str, text: &str) {
        let dir = self.repo.join(".encordia/workflows");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}.yaml")), text).unwrap();
    }

    fn write_skill(&self, name: &str) {
        let dir = self.repo.join(".agents/skills").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), "# skill\n").unwrap();
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, String) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", format!("127.0.0.1:{PORT}"))
            .header("authorization", format!("Bearer {TOKEN}"));
        let body = match body {
            Some(body) => {
                builder = builder.header("content-type", "application/json");
                Body::from(body.to_string())
            }
            None => Body::empty(),
        };
        let response = self
            .router
            .clone()
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        let (status, text) = self.send("GET", uri, None).await;
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    /// `POST /api/projects/{project_id}/workflows` with `body` over the
    /// defaults (the project root as `cwd`).
    async fn launch_in(&self, project: &str, body: Value) -> (StatusCode, String) {
        let mut full = json!({ "template": "flow", "cwd": self.repo.to_str().unwrap() });
        for (key, value) in body.as_object().unwrap() {
            full[key] = value.clone();
        }
        self.send(
            "POST",
            &format!("/api/projects/{project}/workflows"),
            Some(full),
        )
        .await
    }

    async fn launch(&self, body: Value) -> (StatusCode, String) {
        self.launch_in(&self.project_id.to_string(), body).await
    }

    /// Launches `flow` (which must be written) and returns its id.
    async fn launch_ok(&self, body: Value) -> i64 {
        let (status, text) = self.launch(body).await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        json_of(&text)["id"].as_i64().unwrap()
    }

    /// The Workflow's detail without its own `stats` and its units': they
    /// are read from the Archive, which a Source's session reaches on the
    /// indexer's own time, and a live Workflow's time goes up to now, so a
    /// test comparing two reads of a Workflow would see them change on
    /// their own.
    async fn detail(&self, id: i64) -> Value {
        let (status, mut body) = self.get(&format!("/api/workflows/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body.as_object_mut().unwrap().remove("stats");
        for step in body["steps"].as_array_mut().into_iter().flatten() {
            for unit in step["items"].as_array_mut().into_iter().flatten() {
                unit.as_object_mut().unwrap().remove("stats");
            }
            step.as_object_mut().unwrap().remove("stats");
        }
        body
    }

    async fn workflows(&self) -> Value {
        let (status, body) = self
            .get(&format!("/api/projects/{}/workflows", self.project_id))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// The body of a `GET /api/events` stream, subscribed from now on.
    async fn events(&self) -> Body {
        let response = self
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/events")
                    .header("host", format!("127.0.0.1:{PORT}"))
                    .header("authorization", format!("Bearer {TOKEN}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.into_body()
    }
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| panic!("not JSON: {text:?}"))
}

/// The next SSE event: its name and its JSON data.
async fn next_event(events: &mut Body) -> (String, Value) {
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(10), events.frame())
            .await
            .expect("an event arrives within 10 seconds")
            .expect("the event stream is still open")
            .expect("the event stream read succeeds");
        let Ok(data) = frame.into_data() else {
            continue;
        };
        let text = String::from_utf8(data.to_vec()).unwrap();
        let mut name = None;
        let mut payload = None;
        for line in text.lines() {
            if let Some(value) = line.strip_prefix("event: ") {
                name = Some(value.to_string());
            } else if let Some(value) = line.strip_prefix("data: ") {
                payload = Some(serde_json::from_str(value).unwrap());
            }
        }
        if let (Some(name), Some(payload)) = (name, payload) {
            return (name, payload);
        }
    }
}

#[tokio::test]
async fn launching_a_template_answers_201_and_the_workflow_reads_back_with_its_frozen_steps() {
    // No program exists: `spec` fails at once, `tickets` stays pending.
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);

    let id = setup.launch_ok(json!({ "name": "  my run  " })).await;

    let detail = setup.detail(id).await;
    assert_eq!(detail["id"], id);
    assert_eq!(detail["name"], "my run");
    assert_eq!(detail["project_id"], setup.project_id);
    assert_eq!(detail["template_name"], "flow");
    assert_eq!(detail["cwd"], setup.repo.to_str().unwrap());
    assert_eq!(detail["status"], "failed");
    assert_eq!(detail["stop_reason"], Value::Null);
    assert!(detail["ended_at"].as_str().is_some());
    let started_at = chrono::DateTime::parse_from_rfc3339(detail["started_at"].as_str().unwrap())
        .unwrap()
        .with_timezone(&chrono::Utc);
    assert!((chrono::Utc::now() - started_at).num_seconds().abs() < 60);

    // The steps: the template API's own `Step`s, in template order.
    let (_, template) = setup
        .get(&format!(
            "/api/projects/{}/templates/flow",
            setup.project_id
        ))
        .await;
    let steps = detail["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    for (row, expected) in steps.iter().zip(template["steps"].as_array().unwrap()) {
        assert_eq!(&row["step"], expected);
    }
    assert_eq!(steps[0]["step"]["id"], "spec");
    assert_eq!(steps[1]["step"]["id"], "tickets");
    assert_eq!(steps[0]["status"], "failed");
    assert_eq!(steps[1]["status"], "pending");
    for key in [
        "session",
        "deliverable",
        "failure",
        "started_at",
        "ended_at",
    ] {
        assert_eq!(steps[1][key], Value::Null, "{key}");
    }
}

#[tokio::test]
async fn an_empty_or_absent_name_becomes_the_template_and_the_launch_date_and_time_in_local_time() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);
    let stamp = || {
        chrono::Local::now()
            .format("flow %Y-%m-%d %H:%M")
            .to_string()
    };

    let before = stamp();
    let absent = setup.launch_ok(json!({})).await;
    let empty = setup.launch_ok(json!({ "name": "" })).await;
    let blank = setup.launch_ok(json!({ "name": "   " })).await;
    let after = stamp();

    for id in [absent, empty, blank] {
        let name = setup.detail(id).await["name"].as_str().unwrap().to_string();
        assert!(name == before || name == after, "{name:?}");
    }
}

#[tokio::test]
async fn two_workflows_may_share_a_name() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);

    let first = setup.launch_ok(json!({ "name": "same" })).await;
    let second = setup.launch_ok(json!({ "name": "same" })).await;

    assert_ne!(first, second);
    assert_eq!(setup.detail(first).await["name"], "same");
    assert_eq!(setup.detail(second).await["name"], "same");
}

#[tokio::test]
async fn a_name_that_is_too_long_or_holds_a_control_character_answers_400() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);

    for name in ["n".repeat(101), "two\nlines".to_string()] {
        let (status, text) = setup.launch(json!({ "name": name })).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{name:?}: {text}");
        assert!(!text.is_empty());
    }
    let just_fits = "n".repeat(100);
    let (status, text) = setup.launch(json!({ "name": just_fits })).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    assert_eq!(setup.workflows().await.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_directory_that_is_not_the_project_root_nor_one_of_its_worktrees_answers_400() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);
    let outside = setup.repo.parent().unwrap().to_path_buf();
    let inside = setup.repo.join("src");
    std::fs::create_dir_all(&inside).unwrap();

    for cwd in [
        outside.to_str().unwrap().to_string(),
        inside.to_str().unwrap().to_string(),
        format!("{}/..", setup.repo.display()),
        "relative".to_string(),
        String::new(),
    ] {
        let (status, text) = setup.launch(json!({ "cwd": cwd })).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{cwd:?}: {text}");
        assert!(text.contains("root"), "{text}");
    }
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn an_unknown_project_none_or_a_malformed_id_answers_404() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);

    for project in [
        (setup.project_id + 100).to_string(),
        "none".to_string(),
        "abc".to_string(),
        "-1".to_string(),
    ] {
        let (status, text) = setup.launch_in(&project, json!({})).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "launch in {project}: {text}");
        let (status, _) = setup
            .get(&format!("/api/projects/{project}/workflows"))
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "list of {project}");
    }
}

#[tokio::test]
async fn a_template_that_is_not_in_the_projects_listing_answers_404() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);

    for template in ["missing", "../flow", "flow.yaml", ""] {
        let (status, text) = setup.launch(json!({ "template": template })).await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{template:?}: {text}");
    }
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn an_invalid_template_answers_422_with_its_errors_and_launches_nothing() {
    let setup = Setup::new().await;
    setup.write_template(
        "flow",
        &template_of(&[step("a", "needs: [missing]"), step("a", "skills: [nope]")]),
    );
    let (_, template) = setup
        .get(&format!(
            "/api/projects/{}/templates/flow",
            setup.project_id
        ))
        .await;
    let errors = template["errors"].as_array().unwrap();
    assert!(errors.len() >= 2, "{template}");

    let (status, text) = setup.launch(json!({})).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    for error in errors {
        let message = error["message"].as_str().unwrap();
        assert!(text.contains(message), "{message:?} is in {text:?}");
        let line = error["line"].as_u64().unwrap();
        assert!(text.contains(&format!("line {line}")), "{text}");
    }
    assert_eq!(setup.workflows().await, json!([]));
}

/// A template whose steps `a` and `c` ask for an input and `b` does not.
fn asking_template() -> String {
    template_of(&[
        step("a", "input: The feature idea"),
        step("b", ""),
        step("c", "input: The audience"),
    ])
}

#[tokio::test]
async fn a_workflow_launched_with_inputs_shows_each_text_verbatim_on_its_step_row() {
    let setup = Setup::new().await;
    setup.write_template("flow", &asking_template());
    let idea = "  Add a dark mode\n\n- tables too\n  - and charts  \n";

    let id = setup
        .launch_ok(json!({ "inputs": { "a": idea, "c": "Maintainers" } }))
        .await;

    let detail = setup.detail(id).await;
    let steps = detail["steps"].as_array().unwrap();
    assert_eq!(steps[0]["input"], idea);
    assert_eq!(steps[1]["input"], Value::Null);
    assert_eq!(steps[2]["input"], "Maintainers");
}

#[tokio::test]
async fn a_template_that_asks_for_nothing_launches_without_inputs_and_its_rows_have_no_input() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);

    let id = setup.launch_ok(json!({})).await;
    let with_empty = setup.launch_ok(json!({ "inputs": {} })).await;

    for id in [id, with_empty] {
        for row in setup.detail(id).await["steps"].as_array().unwrap() {
            assert_eq!(row.get("input"), Some(&Value::Null));
        }
    }
}

#[tokio::test]
async fn a_launch_whose_inputs_are_wrong_answers_400_naming_each_step_and_creates_nothing() {
    let setup = Setup::new().await;
    setup.write_template("flow", &asking_template());

    // (inputs, steps the message names, ids it must not name)
    let cases = [
        (json!({ "c": "ok" }), vec!["a"], vec!["b", "c"]),
        (json!({ "a": "ok" }), vec!["c"], vec!["a", "b"]),
        (json!({}), vec!["a", "c"], vec!["b"]),
        (
            json!({ "a": "   \n\t ", "c": "ok" }),
            vec!["a"],
            vec!["b", "c"],
        ),
        (json!({ "a": "ok", "c": "" }), vec!["c"], vec!["a", "b"]),
        (
            json!({ "a": "ok", "b": "not asked", "c": "ok" }),
            vec!["b"],
            vec!["a", "c"],
        ),
        (
            json!({ "a": "ok", "c": "ok", "nope": "x" }),
            vec!["nope"],
            vec!["a", "b", "c"],
        ),
    ];
    for (inputs, named, not_named) in cases {
        let (status, text) = setup.launch(json!({ "inputs": inputs })).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{inputs}: {text}");
        for id in named {
            assert!(text.contains(&format!("{id:?}")), "{id} is in {text:?}");
        }
        for id in not_named {
            assert!(
                !text.contains(&format!("{id:?}")),
                "{id} is not in {text:?}"
            );
        }
    }
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn every_problem_of_the_inputs_is_listed_one_per_line_in_the_templates_step_order() {
    let setup = Setup::new().await;
    setup.write_template("flow", &asking_template());

    let (status, text) = setup
        .launch(json!({ "inputs": { "b": "not asked", "c": " ", "zzz": "x" } }))
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    let lines: Vec<&str> = text.lines().filter(|line| line.contains("step")).collect();
    let position = |id: &str| {
        lines
            .iter()
            .position(|line| line.contains(&format!("{id:?}")))
    };
    let (a, b, c) = (position("a"), position("b"), position("c"));
    assert!(a.is_some() && b.is_some() && c.is_some(), "{text}");
    assert!(a < b && b < c, "{text}");
    assert!(text.contains("\"zzz\""), "{text}");
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn an_invalid_template_answers_422_whatever_the_inputs_hold() {
    let setup = Setup::new().await;
    setup.write_template(
        "flow",
        &template_of(&[step("a", "needs: [missing]\ninput: Idea")]),
    );

    for inputs in [json!({}), json!({ "a": "text" }), json!({ "zzz": " " })] {
        let (status, text) = setup.launch(json!({ "inputs": inputs })).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{inputs}: {text}");
    }
    assert_eq!(setup.workflows().await, json!([]));
}

// --- Workflow inputs (milestone 6i, spec #314, ticket #320): the texts of
// the template's `inputs`, given at launch and frozen with the Workflow.

/// A template that asks for the Workflow inputs `branch` and `idea`, and
/// whose step `a` also asks for a Step input.
fn workflow_inputs_template() -> String {
    format!(
        "version: 1\ninputs:\n  - id: branch\n    question: The branch to start from\n  - id: idea\n    question: The feature to build\nsteps:\n{}{}",
        step("a", "input: The audience"),
        step_with("b", "omp", "Build {{idea}} from {{branch}}.", "")
    )
}

#[tokio::test]
async fn a_workflow_launched_with_workflow_inputs_shows_each_question_with_its_text_in_the_templates_order()
 {
    let setup = Setup::new().await;
    setup.write_template("flow", &workflow_inputs_template());
    let idea = "  Add a dark mode\n\n- tables too  \n";

    let id = setup
        .launch_ok(json!({
            "workflow_inputs": { "idea": idea, "branch": "main" },
            "inputs": { "a": "Maintainers" },
        }))
        .await;

    let detail = setup.detail(id).await;
    assert_eq!(
        detail["inputs"],
        json!([
            { "id": "branch", "question": "The branch to start from", "text": "main" },
            { "id": "idea", "question": "The feature to build", "text": idea },
        ])
    );
    // The Step input is untouched, on its own row.
    assert_eq!(row(&detail, "a")["input"], "Maintainers");
}

#[tokio::test]
async fn a_launch_that_only_sends_inputs_still_launches_a_template_without_workflow_inputs() {
    let setup = Setup::new().await;
    setup.write_template("flow", &asking_template());

    let id = setup
        .launch_ok(json!({ "inputs": { "a": "idea", "c": "Maintainers" } }))
        .await;
    let empty = setup
        .launch_ok(json!({
            "workflow_inputs": {},
            "inputs": { "a": "idea", "c": "Maintainers" },
        }))
        .await;

    assert_eq!(setup.detail(id).await["inputs"], json!([]));
    assert_eq!(setup.detail(empty).await["inputs"], json!([]));
}

#[tokio::test]
async fn a_launch_whose_workflow_inputs_are_wrong_lists_every_problem_in_order_and_creates_nothing()
{
    let setup = Setup::new().await;
    setup.write_template("flow", &workflow_inputs_template());

    // Missing `branch`, blank `idea`, an unknown id and a missing Step input.
    let (status, text) = setup
        .launch(json!({ "workflow_inputs": { "idea": " \n", "zzz": "x", "aaa": "y" } }))
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    let lines: Vec<&str> = text.lines().collect();
    let position = |needle: &str| lines.iter().position(|line| line.contains(needle));
    let branch = position("workflow input \"branch\" needs a text");
    let idea = position("workflow input \"idea\" needs a text");
    let aaa = position("no workflow input \"aaa\" in the template");
    let zzz = position("no workflow input \"zzz\" in the template");
    let step_a = position("step \"a\"");
    assert!(
        branch.is_some() && idea.is_some() && aaa.is_some() && zzz.is_some() && step_a.is_some(),
        "{text}"
    );
    assert!(
        branch < idea && idea < aaa && aaa < zzz && zzz < step_a,
        "{text}"
    );
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn a_workflow_input_missing_from_a_launch_is_refused_even_when_the_step_inputs_are_fine() {
    let setup = Setup::new().await;
    setup.write_template("flow", &workflow_inputs_template());

    let (status, text) = setup
        .launch(json!({
            "workflow_inputs": { "branch": "main" },
            "inputs": { "a": "Maintainers" },
        }))
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(
        text.contains("workflow input \"idea\" needs a text"),
        "{text}"
    );
    assert!(!text.contains("\"branch\""), "{text}");
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn a_workflow_launched_before_its_inputs_were_stored_shows_none_and_still_loads() {
    let setup = Setup::new().await;
    setup.write_template("flow", &workflow_inputs_template());
    let id = setup
        .launch_ok(json!({
            "workflow_inputs": { "branch": "main", "idea": "x" },
            "inputs": { "a": "Maintainers" },
        }))
        .await;
    // What a Workflow of an earlier schema holds.
    rusqlite::Connection::open(&setup.db_path)
        .unwrap()
        .execute("UPDATE workflows SET inputs = NULL WHERE id = ?1", [id])
        .unwrap();

    let detail = setup.detail(id).await;

    assert_eq!(detail["inputs"], json!([]));
    assert_eq!(detail["steps"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_template_with_for_each_steps_launches_with_the_items_of_each_still_unknown() {
    let setup = Setup::new().await;
    setup.write_template(
        "flow",
        &template_of(&[
            step("spec", ""),
            step("each", "for_each: spec"),
            step("plain", "needs: [spec]"),
        ]),
    );

    let id = setup.launch_ok(json!({})).await;

    let detail = setup.detail(id).await;
    assert_eq!(row(&detail, "each")["step"]["for_each"], "spec");
    assert_eq!(row(&detail, "each")["items"], Value::Null);
    assert!(row(&detail, "each").get("current_item").is_none());
    assert_eq!(row(&detail, "plain")["items"], Value::Null);
}

#[tokio::test]
async fn a_step_on_a_source_serve_does_not_index_answers_422_naming_it_and_its_steps() {
    let setup = Setup::indexing(&[Source::Omp]).await;
    setup.write_template(
        "flow",
        &template_of(&[
            step_with("spec", "omp", "Write.", ""),
            step_with("tickets", "claude-code", "Split.", "needs: [spec]"),
            step_with("review", "claude-code", "Review.", "needs: [tickets]"),
        ]),
    );

    let (status, text) = setup.launch(json!({})).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert!(
        text.contains("claude-code (steps tickets, review)"),
        "{text}"
    );
    assert!(!text.contains("spec"), "{text}");
    assert_eq!(setup.workflows().await, json!([]));

    // A template whose steps all run on the indexed Source still runs.
    let id = setup.run(&[step_with("spec", "omp", "Write.", "")]).await;
    assert_eq!(setup.finished(id).await["status"], "done");
}

#[tokio::test]
async fn an_opencode_step_on_a_serve_that_does_not_index_opencode_answers_422_naming_its_steps_and_launches_nothing()
 {
    let setup = Setup::indexing(&[Source::Omp, Source::ClaudeCode]).await;
    setup.write_template(
        "flow",
        &template_of(&[
            step("spec", ""),
            step_with("build", "opencode", "Build.", "needs: [spec]"),
            step_with("review", "opencode", "Review.", "needs: [build]"),
        ]),
    );

    let (status, text) = setup.launch(json!({})).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert!(text.contains("opencode (steps build, review)"), "{text}");
    assert!(!text.contains("spec"), "{text}");
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn an_opencode_template_that_breaks_the_rules_has_the_same_errors_in_the_route_and_the_launch()
 {
    let setup = Setup::new().await;
    setup.write_template(
        "flow",
        &template_of(&[
            "  - id: build\n    source: opencode\n    model: plain\n    effort: low\n    interactive: false\n    prompt: Build.\n    permissions: edits\n".to_string(),
        ]),
    );
    let (_, template) = setup
        .get(&format!(
            "/api/projects/{}/templates/flow",
            setup.project_id
        ))
        .await;
    let errors = template["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2, "{template}");

    let (status, text) = setup.launch(json!({})).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    for error in errors {
        assert!(text.contains(error["message"].as_str().unwrap()), "{text}");
    }
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn a_project_root_that_no_longer_exists_answers_422() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);
    std::fs::remove_dir_all(&setup.repo).unwrap();

    let (status, text) = setup.launch(json!({})).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert!(text.contains("does not exist"), "{text}");
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn a_project_lists_its_workflows_newest_first_and_an_empty_list_is_empty() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);
    assert_eq!(setup.workflows().await, json!([]));

    let first = setup.launch_ok(json!({ "name": "first" })).await;
    let second = setup.launch_ok(json!({ "name": "second" })).await;

    let list = setup.workflows().await;
    let rows = list.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["id"], second);
    assert_eq!(rows[1]["id"], first);
    assert_eq!(rows[0]["name"], "second");
    assert_eq!(rows[0]["template_name"], "flow");
    assert_eq!(rows[0]["status"], "failed");
    assert!(rows[0]["ended_at"].as_str().is_some());
    assert!(rows[0]["started_at"].as_str().is_some());
    let mut keys: Vec<&str> = rows[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "ended_at",
            "id",
            "name",
            "start",
            "started_at",
            "status",
            "template_name",
            "trigger",
            "worktree_cleanup"
        ]
    );
    assert_eq!(rows[0]["trigger"], Value::Null);
}

#[tokio::test]
async fn another_projects_workflows_are_not_listed() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);
    setup.launch_ok(json!({})).await;
    let other = setup._temp.path().join("other");
    std::fs::create_dir_all(other.join(".git")).unwrap();
    let (status, text) = setup
        .send(
            "POST",
            "/api/projects",
            Some(json!({ "path": other.to_str().unwrap() })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let other_id = json_of(&text)["id"].as_i64().unwrap();

    let (status, list) = setup
        .get(&format!("/api/projects/{other_id}/workflows"))
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(list, json!([]));
}

#[tokio::test]
async fn an_unknown_workflow_or_a_malformed_id_answers_404() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);
    let id = setup.launch_ok(json!({})).await;

    for segment in [(id + 1).to_string(), "abc".to_string(), "-1".to_string()] {
        let (status, _) = setup.get(&format!("/api/workflows/{segment}")).await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{segment}");
    }
}

#[tokio::test]
async fn a_template_edited_or_removed_after_launch_does_not_change_the_workflow_read_back() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);
    let id = setup.launch_ok(json!({ "name": "frozen" })).await;
    let before = setup.detail(id).await;
    let list_before = setup.workflows().await;

    // Edited: another step list, another prompt.
    setup.write_template("flow", &template_of(&[step("other", "")]));
    assert_eq!(setup.detail(id).await, before);
    // Removed, with the skill it named.
    std::fs::remove_file(setup.repo.join(".encordia/workflows/flow.yaml")).unwrap();
    std::fs::remove_dir_all(setup.repo.join(".agents")).unwrap();
    assert_eq!(setup.detail(id).await, before);
    assert_eq!(setup.workflows().await, list_before);
    assert_eq!(before["steps"][0]["step"]["skills"], json!(["tdd"]));
}

#[tokio::test]
async fn a_launch_sends_a_workflow_change_event_naming_the_workflow_and_its_project() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);
    let mut events = setup.events().await;

    let id = setup.launch_ok(json!({})).await;

    assert_eq!(
        next_event(&mut events).await,
        (
            "workflow-change".to_string(),
            json!({ "workflow_id": id, "project_id": setup.project_id })
        )
    );
}

#[tokio::test]
async fn a_refused_launch_sends_no_event() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);
    let mut events = setup.events().await;

    let (status, _) = setup.launch(json!({ "template": "missing" })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let more = tokio::time::timeout(Duration::from_millis(500), next_event(&mut events)).await;
    assert!(more.is_err(), "unexpected event {more:?}");
}

// --- Running steps (ticket #101): fake Sources, real processes.

/// One autonomous step named `id` on `source` (`omp` | `claude-code`),
/// model `m-<id>`, effort `low`, with `extra` lines after its prompt.
fn step_with(id: &str, source: &str, prompt: &str, extra: &str) -> String {
    let extra: String = extra.lines().map(|line| format!("    {line}\n")).collect();
    // OpenCode names its model as `provider/model`.
    let model = if source == "opencode" {
        format!("p/m-{id}")
    } else {
        format!("m-{id}")
    };
    format!(
        "  - id: {id}\n    source: {source}\n    model: {model}\n    effort: low\n    interactive: false\n    prompt: {prompt}\n{extra}"
    )
}

/// The row of step `id` in a Workflow's detail.
fn row<'a>(detail: &'a Value, id: &str) -> &'a Value {
    detail["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["step"]["id"] == id)
        .unwrap_or_else(|| panic!("no step {id} in {detail}"))
}

fn at(value: &Value) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339(
        value.as_str().unwrap_or_else(|| panic!("no date: {value}")),
    )
    .unwrap()
    .with_timezone(&chrono::Utc)
}

/// Why a step or item whose session has no Marked reply fails.
const NO_MARKED_REPLY: &str =
    "no deliverable: the session has no reply between `<deliverable>` and `</deliverable>`";

/// Why a step whose resumed session added no Marked reply fails.
const NO_NEW_MARKED_REPLY: &str = "no deliverable: the session has no new marked reply";

/// What the `409` of a Step done without a Marked reply tells the user.
const ASK_FOR_DELIVERABLE: &str =
    "ask the agent for its deliverable between a line `<deliverable>` and a line `</deliverable>`";

/// Whether `text` has a line holding only a deliverable tag.
fn has_tag_line(text: &str) -> bool {
    text.lines()
        .any(|line| matches!(line.trim(), "<deliverable>" | "</deliverable>"))
}

/// The stored deliverable of step `id`, which holds no tag.
fn deliverable(detail: &Value, id: &str) -> String {
    let text = row(detail, id)["deliverable"]
        .as_str()
        .unwrap_or_else(|| panic!("step {id} has no deliverable: {detail}"))
        .to_string();
    assert!(!has_tag_line(&text), "step {id} keeps the tags: {text}");
    text
}

impl Setup {
    /// Polls the Workflow until `ready` holds for its detail (20 seconds
    /// at most) and returns that detail.
    async fn wait_for(&self, id: i64, what: &str, ready: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let detail = self.detail(id).await;
            if ready(&detail) {
                return detail;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {detail:#}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The Workflow once it is `done` or `failed` (nothing else runs).
    async fn finished(&self, id: i64) -> Value {
        self.wait_for(id, "the workflow to finish", |detail| {
            matches!(detail["status"].as_str(), Some("done" | "failed"))
        })
        .await
    }

    /// Writes the template `flow` made of `steps` and launches it.
    async fn run(&self, steps: &[String]) -> i64 {
        self.write_template("flow", &template_of(steps));
        self.launch_ok(json!({})).await
    }
}

impl Setup {
    /// The `PWD` each start of the fake `program` (`claude` or `omp`) got
    /// in its environment, sorted (see [`write_fake`]).
    fn pwd_of_starts(&self, program: &str) -> Vec<String> {
        let log = self
            .repo
            .parent()
            .unwrap()
            .join("bin")
            .join(format!("{program}.pwd"));
        let mut starts: Vec<String> = std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        starts.sort();
        starts
    }
}

#[tokio::test]
async fn a_step_process_of_each_source_starts_with_pwd_the_workflows_directory() {
    for (source, program) in [
        ("claude-code", "claude"),
        ("omp", "omp"),
        ("opencode", "opencode"),
    ] {
        let setup = Setup::faked().await;
        let id = setup.run(&[step_with("only", source, "do only", "")]).await;

        let detail = setup.finished(id).await;

        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        assert_eq!(
            setup.pwd_of_starts(program),
            [setup.repo.to_str().unwrap()],
            "{source}"
        );
    }
}

#[tokio::test]
async fn an_item_of_a_parallel_step_starts_with_pwd_its_worktree() {
    let setup = Setup::faked().await;
    setup.git_init();
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    let id = setup.run_parallel_items(&block, "").await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    // `tickets` runs in the Workflow's directory, each item in its own
    // worktree; `review` (Claude Code) in the Workflow's directory again.
    let worktree = |item: &str| setup.worktrees.join(id.to_string()).join(item);
    let mut expected = vec![
        setup.repo.to_str().unwrap().to_string(),
        worktree("t1").to_str().unwrap().to_string(),
        worktree("t2").to_str().unwrap().to_string(),
    ];
    expected.sort();
    assert_eq!(setup.pwd_of_starts("omp"), expected);
    assert_eq!(
        setup.pwd_of_starts("claude"),
        [setup.repo.to_str().unwrap()]
    );
}

#[tokio::test]
async fn an_autonomous_opencode_step_runs_to_done_on_the_session_encordia_chose_with_its_prompt_on_stdin()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let id = setup
        .run(&[
            step_with("build", "opencode", "Build it.", "permissions: all"),
            // The same prompt on a Source that takes it as an argument: what
            // the prompt is, as encordia builds it.
            step_with("twin", "omp", "Build it.", "permissions: all"),
            step_with("review", "omp", "Review it.", "needs: [build]"),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let build = row(&detail, "build");
    assert_eq!(build["status"], "done");
    assert_eq!(build["failure"], Value::Null);
    let session = session_id(&detail, "build");
    assert_eq!(build["session"]["source"], "opencode");
    assert!(
        session.starts_with("ses_") && session.len() == 30,
        "OpenCode's id format: {session}"
    );
    // `--auto` for `permissions: all`, the model with the effort as its
    // variant, the Workflow's directory, no `--` and no message argument.
    let text = deliverable(&detail, "build");
    let repo = setup.repo.to_str().unwrap();
    assert!(
        text.starts_with(&format!(
            "args: run --standalone --session {session} --format json --model p/m-build#low --auto\ncwd:{repo}\n"
        )),
        "{text}"
    );
    // The prompt reached stdin exactly as encordia built it.
    assert_eq!(
        echoed_prompt(&text),
        echoed_prompt(&deliverable(&detail, "twin"))
    );
    assert!(step_part(&text).starts_with("Build it."), "{text}");
    assert!(
        deliverable(&detail, "review").contains(&format!("### build\n\n{text}")),
        "the Deliverable is handed on"
    );
    // Its session, cost figures and Step diff are those of any step.
    let (_, raw) = setup.get(&format!("/api/workflows/{id}")).await;
    let stats = &row(&raw, "build")["stats"];
    assert_eq!(stats["by_model"][0]["model"], "fake-model", "{stats:#}");
    assert_eq!(stats["by_model"][0]["llm_calls"], 1, "{stats:#}");
    assert_eq!(setup.diff_of(id, "build").await["state"], "frozen");
}

#[tokio::test]
async fn a_prompt_that_starts_with_a_dash_or_holds_quotes_reaches_opencode_on_stdin_as_written() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with(
            "build",
            "opencode",
            "\"--model=x it's \\\"quoted\\\"\"",
            "",
        )])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let text = deliverable(&detail, "build");
    assert!(
        step_part(&text).starts_with("--model=x it's \"quoted\""),
        "{text}"
    );
}

#[tokio::test]
async fn an_opencode_step_that_exits_non_zero_fails_with_the_message_of_its_last_error_line_else_with_its_exit_code()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with(
                "with-message",
                "opencode",
                "FAKE_ERROR_LINE=boom FAKE_EXIT_LATE x",
                "",
            ),
            step_with("without-message", "opencode", "FAKE_EXIT_LATE x", ""),
            step_with("exit-zero", "opencode", "FAKE_ERROR_LINE=ignored x", ""),
            step_with("after", "omp", "after", "needs: [with-message]"),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert_eq!(
        row(&detail, "with-message")["failure"],
        "opencode: fake error: boom"
    );
    assert_eq!(row(&detail, "without-message")["failure"], "exit code 3");
    // An error line followed by a clean exit is not a failure: the existing
    // path reads the deliverable.
    assert_eq!(row(&detail, "exit-zero")["status"], "done");
    assert_eq!(row(&detail, "after")["status"], "pending");
}

#[tokio::test]
async fn an_opencode_step_whose_program_is_missing_fails_and_the_other_sources_still_run() {
    let setup = Setup::without_opencode().await;
    let id = setup
        .run(&[
            step_with("build", "opencode", "Build.", ""),
            step_with("independent", "omp", "do independent", ""),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    let build = row(&detail, "build");
    assert_eq!(build["status"], "failed");
    let failure = build["failure"].as_str().unwrap();
    assert!(
        failure.contains(MISSING_PROGRAM) && failure.contains("not found on PATH"),
        "{failure}"
    );
    assert_eq!(build["session"], Value::Null);
    assert_eq!(row(&detail, "independent")["status"], "done");
}

#[tokio::test]
async fn a_chain_of_two_steps_hands_the_first_deliverable_to_the_second_on_each_source() {
    for (first, second) in [
        ("omp", "claude-code"),
        ("claude-code", "omp"),
        ("opencode", "omp"),
        ("omp", "opencode"),
    ] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with("first", first, "Write the spec.", "skills: [tdd]"),
                step_with("second", second, "Split it.", "needs: [first]"),
            ])
            .await;

        let detail = setup.finished(id).await;

        assert_eq!(
            detail["status"], "done",
            "{first} then {second}: {detail:#}"
        );
        assert_eq!(detail["stop_reason"], Value::Null);
        assert!(at(&detail["ended_at"]) >= at(&detail["started_at"]));

        let one = row(&detail, "first");
        let two = row(&detail, "second");
        assert_eq!(one["status"], "done");
        assert_eq!(two["status"], "done");
        assert_eq!(one["failure"], Value::Null);
        assert!(at(&two["started_at"]) >= at(&one["ended_at"]), "{detail:#}");
        assert!(at(&two["ended_at"]) >= at(&two["started_at"]));

        // Each step ran in its own session of its Source, which the Archive
        // holds, and which is not a Launched session.
        for (step, source) in [(one, first), (two, second)] {
            assert_eq!(step["session"]["source"], source);
            let session_id = step["session"]["session_id"].as_str().unwrap();
            let (status, session) = setup
                .get(&format!("/api/sessions/{source}/{session_id}"))
                .await;
            assert_eq!(status, StatusCode::OK, "{source}/{session_id}");
            assert_eq!(session["launched"], false);
        }

        // The first step got its prompt, its skill, the step's model and
        // effort, in the Workflow's directory.
        let spec = deliverable(&detail, "first");
        let repo = setup.repo.to_str().unwrap();
        let first_session = one["session"]["session_id"].as_str().unwrap();
        let flags = match first {
            "omp" => "args: -p --mode json --model m-first --thinking low\n".to_string(),
            "opencode" => format!(
                "args: run --standalone --session {first_session} --format json --model p/m-first#low\n"
            ),
            _ => format!(
                "args: -p --output-format stream-json --verbose --session-id {first_session} --model m-first --effort low\n"
            ),
        };
        assert!(spec.starts_with(&flags), "{spec}");
        assert!(spec.contains(&format!("\ncwd:{repo}\n")), "{spec}");
        assert!(spec.contains("\n\nWrite the spec.\n"), "{spec}");
        assert!(spec.contains("`.agents/skills/tdd/SKILL.md`"), "{spec}");

        // The second step's prompt holds the first's deliverable, verbatim,
        // under the first step's heading.
        let tickets = deliverable(&detail, "second");
        assert!(tickets.contains("\n\nSplit it.\n"), "{tickets}");
        assert!(
            tickets.contains(&format!("### first\n\n{spec}")),
            "{tickets}"
        );
    }
}

/// The heading and the text `write_skill` gives the skill `tdd`, then the
/// step's own part: what an echoed prompt holds in that order.
fn assert_skill_before_the_step_part(echoed: &str, step_prompt: &str) {
    let prompt = echoed_prompt(echoed);
    let skill = prompt
        .find("# Skill `.agents/skills/tdd/SKILL.md`\n\n# skill\n\n# Step\n\n")
        .unwrap_or_else(|| panic!("no Inlined skill in {echoed:?}"));
    let instruction = prompt.find("Give this session's deliverable").unwrap();
    let step = prompt.find(step_prompt).unwrap();
    assert!(skill < instruction && instruction < step, "{echoed:?}");
    assert!(!prompt.contains("Read and follow"), "{echoed:?}");
}

#[tokio::test]
async fn a_prompt_holds_the_text_of_its_skills_before_the_steps_own_prompt() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("auto", "omp", "Write the spec.", "skills: [tdd]"),
            tui_step(
                "talk",
                "omp",
                "Talk it over.",
                "needs: [auto]\nskills: [tdd]",
            ),
        ])
        .await;
    let detail = setup
        .wait_for(id, "talk to wait", |detail| {
            row(detail, "talk")["status"] == "waiting"
        })
        .await;

    assert_skill_before_the_step_part(&deliverable(&detail, "auto"), "Write the spec.");
    let replies = setup.replies("omp", &session_id(&detail, "talk"), 1).await;
    assert_skill_before_the_step_part(replies.last().unwrap(), "Talk it over.");
}

#[tokio::test]
async fn the_prompt_of_an_item_holds_the_text_of_the_skills_of_its_step_first() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1")]);
    let marker = setup.reply_marker("items", &block);
    let id = setup
        .run(&[
            step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
            step_with(
                "implement",
                "omp",
                "do implement",
                "for_each: tickets\nskills: [tdd]",
            ),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let item = item_row(&detail, "implement", "t1")["deliverable"]
        .as_str()
        .unwrap();
    assert_skill_before_the_step_part(item, "do implement");
}

#[tokio::test]
async fn a_later_step_whose_skill_became_unreadable_fails_naming_it_and_a_retry_reads_it_again() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("first", "omp", "Write.", "gate: true"),
            step_with(
                "second",
                "omp",
                "Split it.",
                "needs: [first]\nskills: [tdd]",
            ),
        ])
        .await;
    setup.waiting(id, "first").await;
    let skill = setup.repo.join(".agents/skills/tdd/SKILL.md");
    std::fs::write(&skill, NOT_UTF8).unwrap();

    let (status, body) = setup.approve(id, "first").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "failed", "{detail:#}");
    let second = row(&detail, "second");
    assert_eq!(second["status"], "failed", "{detail:#}");
    let failure = second["failure"].as_str().unwrap();
    assert!(
        failure.starts_with("skill tdd: cannot read .agents/skills/tdd/SKILL.md: "),
        "{failure}"
    );
    assert_eq!(second["session"], Value::Null, "{detail:#}");

    // Fixed, the step is retried on the text as it is now.
    std::fs::write(&skill, "# fixed\n").unwrap();
    let (status, body) = setup.retry(id, "second").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert!(
        echoed_prompt(&deliverable(&detail, "second")).contains("# fixed"),
        "{detail:#}"
    );
}

const NOT_UTF8: [u8; 3] = [0xff, 0xfe, 0xfd];

#[tokio::test]
async fn a_launch_with_a_skill_that_cannot_be_read_answers_422_naming_it_and_creates_nothing() {
    let setup = Setup::faked().await;
    setup.write_template(
        "flow",
        &template_of(&[step_with("only", "omp", "Write.", "skills: [tdd]")]),
    );
    let skill = setup.repo.join(".agents/skills/tdd/SKILL.md");
    std::fs::write(&skill, NOT_UTF8).unwrap();

    let (status, text) = setup.launch(json!({})).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert!(
        text.contains("step only: skill tdd: cannot read .agents/skills/tdd/SKILL.md: "),
        "{text}"
    );
    assert_eq!(setup.workflows().await, json!([]));

    std::fs::write(&skill, "# fixed\n").unwrap();
    let (status, text) = setup.launch(json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
}

#[tokio::test]
async fn a_retry_with_a_skill_that_cannot_be_read_answers_422_and_changes_nothing() {
    let setup = Setup::faked().await;
    setup.write_skill("review");
    let (marker, release) = setup.fail_until("draft");
    let id = setup
        .run(&[
            step_with("draft", "omp", &format!("{marker} Write."), "skills: [tdd]"),
            step_with("last", "omp", "Finish.", "needs: [draft]\nskills: [review]"),
        ])
        .await;
    let failed = setup.finished(id).await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    std::fs::write(&release, "").unwrap();
    let skills = setup.repo.join(".agents/skills");

    // The skill of a pending step, then the skill of the retried step.
    for (name, step) in [("review", "last"), ("tdd", "draft")] {
        let skill = skills.join(name).join("SKILL.md");
        std::fs::write(&skill, NOT_UTF8).unwrap();
        let (status, body) = setup.retry(id, "draft").await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(
            body.contains(&format!("step {step}: skill {name}: cannot read")),
            "{body}"
        );
        assert_eq!(setup.detail(id).await, failed);
        std::fs::write(&skill, "# fixed\n").unwrap();
    }

    let (status, body) = setup.retry(id, "draft").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
}

#[tokio::test]
async fn a_resume_with_a_skill_that_cannot_be_read_answers_422_and_changes_nothing() {
    let setup = Setup::faked().await;
    let (marker, release) = setup.wait_until("work");
    let id = setup
        .run(&[step_with(
            "work",
            "omp",
            &format!("{marker} Work."),
            "skills: [tdd]",
        )])
        .await;
    setup.hanging(1).await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let stopped = setup.detail(id).await;
    std::fs::write(&release, "").unwrap();
    let skill = setup.repo.join(".agents/skills/tdd/SKILL.md");
    std::fs::write(&skill, NOT_UTF8).unwrap();

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("step work: skill tdd: cannot read"), "{body}");
    assert_eq!(setup.detail(id).await, stopped);

    std::fs::write(&skill, "# fixed\n").unwrap();
    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[tokio::test]
async fn a_takeover_of_a_reloaded_workflow_with_a_skill_that_cannot_be_read_answers_422() {
    let setup = Setup::faked().await;
    setup.write_skill("review");
    let id = setup
        .run(&[
            step_with("draft", "omp", "FAKE_EXIT_LATE Write.", ""),
            step_with("last", "omp", "Finish.", "needs: [draft]\nskills: [review]"),
        ])
        .await;
    let failed = setup.finished(id).await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    let skill = setup.repo.join(".agents/skills/review/SKILL.md");
    std::fs::write(&skill, NOT_UTF8).unwrap();

    let (status, body) = setup.takeover(id, "draft").await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body.contains("step last: skill review: cannot read"),
        "{body}"
    );
    assert_eq!(setup.detail(id).await, failed);
    assert_eq!(setup.terminal_count().await, 0);
}

#[tokio::test]
async fn a_steps_session_carries_its_workflow_in_the_session_lists_and_detail() {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        setup.write_template(
            "flow",
            &template_of(&[
                step_with("first", source, "Write.", ""),
                step_with("second", source, "Split.", "needs: [first]"),
            ]),
        );
        let id = setup.launch_ok(json!({ "name": "Release run" })).await;
        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "done", "{source}: {detail:#}");

        let (_, all) = setup.get("/api/sessions").await;
        let (_, project) = setup
            .get(&format!("/api/projects/{}", setup.project_id))
            .await;
        let lists = [
            ("GET /api/sessions", &all),
            ("project page", &project["sessions"]),
        ];
        for step in ["first", "second"] {
            let session = &row(&detail, step)["session"];
            let session_id = session["session_id"].as_str().unwrap();
            let expected =
                json!({ "id": id, "name": "Release run", "step_id": step, "item_id": null });

            for (what, list) in lists {
                let listed = list
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| row["session_id"] == session_id)
                    .unwrap_or_else(|| panic!("{what} lacks {session_id}: {list}"));
                assert_eq!(listed["workflow"], expected, "{source} {what} {step}");
            }
            let (status, archived) = setup
                .get(&format!("/api/sessions/{source}/{session_id}"))
                .await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(archived["workflow"], expected, "{source} detail {step}");
        }
    }
}

#[tokio::test]
async fn steps_that_do_not_need_each_other_run_together_and_a_step_needing_both_waits_for_them() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("a", "omp", "do a FAKE_SLEEP", ""),
            step_with("b", "claude-code", "do b FAKE_SLEEP", ""),
            step_with("c", "omp", "do c", "needs: [a, b]"),
        ])
        .await;

    let together = setup
        .wait_for(id, "a and b to run together", |detail| {
            row(detail, "a")["status"] == "running" && row(detail, "b")["status"] == "running"
        })
        .await;
    assert_eq!(together["status"], "running");
    assert_eq!(together["ended_at"], Value::Null);
    assert_eq!(row(&together, "c")["status"], "pending");

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let latest = at(&row(&detail, "a")["ended_at"]).max(at(&row(&detail, "b")["ended_at"]));
    assert!(at(&row(&detail, "c")["started_at"]) >= latest, "{detail:#}");
    let c = deliverable(&detail, "c");
    assert!(
        c.contains(&format!("### a\n\n{}", deliverable(&detail, "a"))),
        "{c}"
    );
    assert!(
        c.contains(&format!("### b\n\n{}", deliverable(&detail, "b"))),
        "{c}"
    );
}

#[tokio::test]
async fn a_step_gets_the_deliverables_its_template_names_not_only_those_of_its_needs() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("spec", "omp", "do spec", ""),
            step_with("build", "omp", "do build", "needs: [spec]"),
            step_with(
                "review",
                "claude-code",
                "do review",
                "needs: [build]\ndeliverables_from: [spec, build]",
            ),
            step_with(
                "alone",
                "omp",
                "do alone",
                "needs: [spec]\ndeliverables_from: []",
            ),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let review = deliverable(&detail, "review");
    let spec_at = review.find("### spec\n\n").expect("the spec's heading");
    let build_at = review.find("### build\n\n").expect("the build's heading");
    assert!(spec_at < build_at, "{review}");
    assert!(review.contains(&deliverable(&detail, "spec")), "{review}");
    assert!(review.contains(&deliverable(&detail, "build")), "{review}");
    let alone = deliverable(&detail, "alone");
    assert!(!alone.contains("Deliverables of previous steps"), "{alone}");
    assert!(!alone.contains("### spec"), "{alone}");
    // The default is the direct needs: `build` got `spec`'s deliverable.
    assert!(deliverable(&detail, "build").contains("### spec"));
}

#[tokio::test]
async fn a_step_gets_the_permission_flag_of_its_source_and_none_by_default() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("omp-default", "omp", "do it", ""),
            step_with("omp-edits", "omp", "do it", "permissions: edits"),
            step_with("omp-all", "omp", "do it", "permissions: all"),
            step_with(
                "claude-default",
                "claude-code",
                "do it",
                "permissions: default",
            ),
            step_with("claude-edits", "claude-code", "do it", "permissions: edits"),
            step_with("claude-all", "claude-code", "do it", "permissions: all"),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let args = |step: &str| {
        let text = deliverable(&detail, step);
        text.lines().next().unwrap().to_string()
    };
    assert!(
        args("omp-default").ends_with("--thinking low"),
        "{}",
        args("omp-default")
    );
    assert!(args("omp-edits").ends_with("--approval-mode write"));
    assert!(args("omp-all").ends_with("--approval-mode yolo"));
    assert!(args("claude-default").ends_with("--effort low"));
    assert!(args("claude-edits").ends_with("--permission-mode acceptEdits"));
    assert!(args("claude-all").ends_with("--permission-mode bypassPermissions"));
}

#[tokio::test]
async fn a_prompt_that_starts_with_a_dash_reaches_each_source_as_a_prompt() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("omp", "omp", "\"--model=x starts with dashes\"", ""),
            step_with("claude", "claude-code", "\"-p starts with a dash\"", ""),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert!(deliverable(&detail, "omp").contains("\n\n--model=x starts with dashes\n"));
    assert!(deliverable(&detail, "claude").contains("\n\n-p starts with a dash\n"));
}

#[tokio::test]
async fn a_step_that_exits_non_zero_fails_its_dependents_stay_pending_and_an_independent_branch_finishes()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("broken", "omp", "do broken FAKE_EXIT_3", ""),
            step_with("after", "claude-code", "do after", "needs: [broken]"),
            step_with("later", "omp", "do later", "needs: [after]"),
            step_with("other", "claude-code", "do other", ""),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert!(at(&detail["ended_at"]) >= at(&detail["started_at"]));
    let broken = row(&detail, "broken");
    assert_eq!(broken["status"], "failed");
    assert_eq!(broken["failure"], "exit code 3");
    assert_eq!(broken["deliverable"], Value::Null);
    assert!(broken["ended_at"].as_str().is_some());
    for pending in ["after", "later"] {
        let step = row(&detail, pending);
        assert_eq!(step["status"], "pending", "{pending}");
        assert_eq!(step["started_at"], Value::Null);
        assert_eq!(step["session"], Value::Null);
    }
    assert_eq!(row(&detail, "other")["status"], "done");
    assert!(deliverable(&detail, "other").contains("do other"));
}

#[tokio::test]
async fn a_step_whose_program_is_missing_fails_and_the_other_source_still_runs() {
    // Claude Code is missing, oh-my-pi is faked.
    let setup = Setup::with_fakes(false, true).await;
    let id = setup
        .run(&[
            step_with("needs-claude", "claude-code", "do it", ""),
            step_with("after", "omp", "do after", "needs: [needs-claude]"),
            step_with("independent", "omp", "do independent", ""),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    let missing = row(&detail, "needs-claude");
    assert_eq!(missing["status"], "failed");
    let failure = missing["failure"].as_str().unwrap();
    assert!(
        failure.contains(MISSING_PROGRAM) && failure.contains("not found"),
        "{failure}"
    );
    assert!(!failure.contains('\n'));
    assert_eq!(missing["session"], Value::Null);
    assert_eq!(row(&detail, "after")["status"], "pending");
    assert_eq!(row(&detail, "independent")["status"], "done");
}

#[tokio::test]
async fn a_session_without_a_reply_fails_its_step_on_each_source() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("omp", "omp", "do it FAKE_NO_REPLY", ""),
            step_with("claude", "claude-code", "do it FAKE_NO_REPLY", ""),
            step_with("after", "omp", "do after", "needs: [omp, claude]"),
            step_with("fine", "omp", "do fine", ""),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    for failed in ["omp", "claude"] {
        let step = row(&detail, failed);
        assert_eq!(step["status"], "failed", "{failed}");
        assert_eq!(step["failure"], NO_MARKED_REPLY, "{failed}");
        assert_eq!(step["deliverable"], Value::Null);
        // Its session is known and archived: only the Reply is missing.
        assert!(step["session"]["session_id"].as_str().is_some());
    }
    assert_eq!(row(&detail, "after")["status"], "pending");
    assert_eq!(row(&detail, "fine")["status"], "done");
}

#[tokio::test]
async fn a_session_that_never_reaches_the_archive_fails_its_step_after_the_delay() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("omp", "omp", "do it FAKE_NO_FILE", ""),
            step_with("claude", "claude-code", "do it FAKE_NO_FILE", ""),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    for failed in ["omp", "claude"] {
        let step = row(&detail, failed);
        assert_eq!(step["status"], "failed", "{failed}");
        assert_eq!(
            step["failure"], "session not found in the Archive",
            "{failed}"
        );
    }
    // oh-my-pi printed its session id before exiting.
    assert!(
        row(&detail, "omp")["session"]["session_id"]
            .as_str()
            .is_some()
    );
}

#[tokio::test]
async fn an_oh_my_pi_process_that_exits_before_printing_its_session_id_fails_its_step() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("omp", "omp", "do it FAKE_NO_SESSION", "")])
        .await;

    let detail = setup.finished(id).await;

    let step = row(&detail, "omp");
    assert_eq!(step["status"], "failed", "{detail:#}");
    assert_eq!(step["failure"], "no session id printed");
    assert_eq!(step["session"], Value::Null);
}

#[tokio::test]
async fn an_oh_my_pi_session_shows_on_the_running_step_as_soon_as_its_id_is_printed() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("omp", "omp", "do it FAKE_SLEEP", "")])
        .await;

    let running = setup
        .wait_for(id, "the session to be linked", |detail| {
            row(detail, "omp")["session"]["session_id"]
                .as_str()
                .is_some()
        })
        .await;

    assert_eq!(row(&running, "omp")["status"], "running");
    assert_eq!(row(&running, "omp")["deliverable"], Value::Null);
    assert_eq!(running["status"], "running");
    assert_eq!(running["ended_at"], Value::Null);
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done");
    assert_eq!(
        row(&detail, "omp")["session"],
        row(&running, "omp")["session"]
    );
}

#[tokio::test]
async fn every_change_of_a_run_sends_a_workflow_change_event() {
    let setup = Setup::faked().await;
    setup.write_template(
        "flow",
        &template_of(&[step_with("only", "claude-code", "do it", "")]),
    );
    let mut events = setup.events().await;

    let id = setup.launch_ok(json!({})).await;
    setup.finished(id).await;

    // Created, running (with its session), done: one event each.
    let change = json!({ "workflow_id": id, "project_id": setup.project_id });
    for _ in 0..3 {
        assert_eq!(
            next_event(&mut events).await,
            ("workflow-change".to_string(), change.clone())
        );
    }
    let more = tokio::time::timeout(Duration::from_millis(300), next_event(&mut events)).await;
    assert!(more.is_err(), "unexpected event {more:?}");
}

#[tokio::test]
async fn the_deliverable_is_the_final_reply_even_when_the_watch_indexed_an_earlier_one_mid_run() {
    let setup = Setup::faked_watched().await;
    let id = setup
        .run(&[
            step_with("omp", "omp", "do it FAKE_DRAFT", ""),
            step_with("claude", "claude-code", "do it FAKE_DRAFT", ""),
        ])
        .await;

    // The fakes write an "early draft" Reply, wait long enough for the
    // watch to index it, then write the final Reply and exit at once.
    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    for step in ["omp", "claude"] {
        let text = deliverable(&detail, step);
        assert!(text.starts_with("args: -p"), "{step}: {text}");
    }
}

// --- Gates (ticket #103): approve or refuse a deliverable.

impl Setup {
    async fn approve(&self, id: i64, step: &str) -> (StatusCode, String) {
        self.send(
            "POST",
            &format!("/api/workflows/{id}/steps/{step}/approve"),
            None,
        )
        .await
    }

    async fn refuse(&self, id: i64, step: &str, comment: &str) -> (StatusCode, String) {
        self.send(
            "POST",
            &format!("/api/workflows/{id}/steps/{step}/refuse"),
            Some(json!({ "comment": comment })),
        )
        .await
    }

    /// The Workflow once its step `step` is `waiting` for its gate.
    async fn waiting(&self, id: i64, step: &str) -> Value {
        self.wait_for(id, &format!("step {step} to wait"), |detail| {
            row(detail, step)["status"] == "waiting"
        })
        .await
    }
}

#[tokio::test]
async fn a_gated_step_waits_once_its_deliverable_is_read_and_approving_it_starts_its_dependents() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with("spec", source, "Write the spec.", "gate: true"),
                step_with("build", "omp", "Build it.", "needs: [spec]"),
                step_with("other", "claude-code", "do other", ""),
            ])
            .await;

        let waiting = setup.waiting(id, "spec").await;

        // The Workflow waits; the dependent does not start; what needs no
        // gate goes on.
        assert_eq!(waiting["status"], "waiting", "{source}");
        assert_eq!(waiting["ended_at"], Value::Null);
        let spec = row(&waiting, "spec");
        assert!(
            spec["deliverable"]
                .as_str()
                .unwrap()
                .contains("Write the spec.")
        );
        assert_eq!(spec["ended_at"], Value::Null);
        assert!(spec["session"]["session_id"].as_str().is_some());
        assert_eq!(row(&waiting, "build")["status"], "pending");
        // Nothing moves while the gate is pending.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let still = setup.detail(id).await;
        assert_eq!(row(&still, "spec")["status"], "waiting");
        assert_eq!(row(&still, "build")["status"], "pending");

        let (status, body) = setup.approve(id, "spec").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        let spec = row(&detail, "spec");
        assert_eq!(spec["status"], "done");
        assert_eq!(spec["deliverable"], row(&waiting, "spec")["deliverable"]);
        assert!(at(&spec["ended_at"]) >= at(&spec["started_at"]));
        let build = deliverable(&detail, "build");
        assert!(
            build.contains(&format!("### spec\n\n{}", deliverable(&detail, "spec"))),
            "{build}"
        );
        assert!(at(&row(&detail, "build")["started_at"]) >= at(&spec["ended_at"]));
        assert_eq!(
            at(&detail["ended_at"]).max(at(&spec["ended_at"])),
            at(&detail["ended_at"])
        );
    }
}

#[tokio::test]
async fn a_refused_gate_resumes_the_same_session_with_the_comment_then_asks_again_and_the_new_deliverable_replaces_the_old()
 {
    for (source, resume_flag) in [("omp", "--resume="), ("claude-code", "--resume ")] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with(
                    "draft",
                    source,
                    "Write the draft.",
                    "gate: true\npermissions: edits",
                ),
                step_with("after", "omp", "Polish it.", "needs: [draft]"),
            ])
            .await;
        let first = setup.waiting(id, "draft").await;
        let old = deliverable(&first, "draft");
        let session = row(&first, "draft")["session"].clone();
        let session_id = session["session_id"].as_str().unwrap().to_string();

        // A comment that looks like a flag is still only a comment.
        let comment = "-make the title shorter";
        let (status, body) = setup.refuse(id, "draft", comment).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

        let second = setup
            .wait_for(id, "the reworked deliverable", |detail| {
                let step = row(detail, "draft");
                step["status"] == "waiting"
                    && step["deliverable"] != row(&first, "draft")["deliverable"]
            })
            .await;

        // The gate is asked again: the Workflow waits, nothing started.
        assert_eq!(second["status"], "waiting", "{source}");
        assert_eq!(row(&second, "after")["status"], "pending");
        let step = row(&second, "draft");
        assert_eq!(step["session"], session, "the same session is resumed");
        assert_eq!(step["failure"], Value::Null);
        // The resume got the session, the step's model, effort and
        // permissions, in the Workflow's directory, and the comment.
        let new = deliverable(&second, "draft");
        assert_ne!(new, old);
        let flags = if source == "omp" {
            format!(
                "args: -p --mode json {resume_flag}{session_id} --model m-draft --thinking low --approval-mode write\n"
            )
        } else {
            format!(
                "args: -p --output-format stream-json --verbose {resume_flag}{session_id} --model m-draft --effort low --permission-mode acceptEdits\n"
            )
        };
        assert!(new.starts_with(&flags), "{new}");
        assert!(
            new.contains(&format!("\ncwd:{}\n", setup.repo.display())),
            "{new}"
        );
        assert!(
            new.ends_with(&format!("\nprompt:\n{comment}\nend")),
            "{new}"
        );
        // The Archive holds one session for the step, resumed in place.
        let (status, archived) = setup
            .get(&format!("/api/sessions/{source}/{session_id}"))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(archived["launched"], false);

        let (status, body) = setup.approve(id, "draft").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        let detail = setup.finished(id).await;

        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        assert_eq!(deliverable(&detail, "draft"), new);
        // The next step got the approved version, not the refused one.
        let after = deliverable(&detail, "after");
        assert!(after.contains(&format!("### draft\n\n{new}")), "{after}");
        assert!(!after.contains(&old), "{after}");
    }
}

#[tokio::test]
async fn a_refused_gate_on_an_opencode_step_continues_its_session_with_the_comment_on_stdin_then_asks_again()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with(
                "draft",
                "opencode",
                "Write the draft.",
                "gate: true\npermissions: all",
            ),
            step_with("after", "omp", "Polish it.", "needs: [draft]"),
        ])
        .await;
    let first = setup.waiting(id, "draft").await;
    let old = deliverable(&first, "draft");
    let session = row(&first, "draft")["session"].clone();
    let session_id = session["session_id"].as_str().unwrap().to_string();

    // A comment that looks like a flag, with quotes and a line break, is
    // still only a comment, and reaches stdin as written.
    let comment = "-make the \"title\" shorter\nand it's short";
    let (status, body) = setup.refuse(id, "draft", comment).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let second = setup
        .wait_for(id, "the reworked deliverable", |detail| {
            let step = row(detail, "draft");
            step["status"] == "waiting"
                && step["deliverable"] != row(&first, "draft")["deliverable"]
        })
        .await;

    // The gate is asked again: the Workflow waits, nothing started.
    assert_eq!(second["status"], "waiting", "{second:#}");
    assert_eq!(row(&second, "after")["status"], "pending");
    let step = row(&second, "draft");
    assert_eq!(step["session"], session, "the same session is continued");
    assert_eq!(step["failure"], Value::Null);
    assert_eq!(step["earlier_sessions"], json!([]));
    // The same command as the first run: the session, the model with its
    // effort and `--auto`, in the Workflow's directory; nothing added.
    let new = deliverable(&second, "draft");
    assert_ne!(new, old);
    let flags = format!(
        "args: run --standalone --session {session_id} --format json --model p/m-draft#low --auto\n"
    );
    assert!(new.starts_with(&flags), "{new}");
    assert!(
        new.contains(&format!("\ncwd:{}\n", setup.repo.display())),
        "{new}"
    );
    assert!(
        new.ends_with(&format!("\nprompt:\n{comment}\nend")),
        "{new}"
    );
    // The Archive holds one session for the step, continued in place.
    let (status, archived) = setup
        .get(&format!("/api/sessions/opencode/{session_id}"))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(archived["launched"], false);

    let (status, body) = setup.approve(id, "draft").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(deliverable(&detail, "draft"), new);
    // The next step got the approved version, not the refused one.
    let after = deliverable(&detail, "after");
    assert!(after.contains(&format!("### draft\n\n{new}")), "{after}");
    assert!(!after.contains(&old), "{after}");
}

// --- The Effort fallback of an OpenCode step (ticket #276, ADR 0027).

/// Why a unit that ran on OpenCode's default has a warning, for a step
/// `unit` of effort `low` (what [`step_with`] writes) on model `p/m-<unit>`.
fn fallback_warning(unit: &str) -> String {
    format!("effort \"low\" is not a variant of p/m-{unit}: ran with OpenCode's default")
}

/// The `--model` value in the flags a fake OpenCode echoed in `reply`.
fn echoed_model(reply: &str) -> &str {
    let flags = reply.lines().next().expect("a first line");
    flags
        .split(" --model ")
        .nth(1)
        .unwrap_or_else(|| panic!("no model in {flags:?}"))
        .split(' ')
        .next()
        .unwrap()
}

#[tokio::test]
async fn an_effort_opencode_does_not_know_runs_the_step_again_on_the_same_session_without_the_variant_and_warns()
 {
    let setup = Setup::faked().await;
    let release = setup.release_path("build");
    let id = setup
        .run(&[step_with(
            "build",
            "opencode",
            &format!("Build it. FAKE_NO_VARIANT FAKE_SLEEP {}", hold(&release)),
            "permissions: all",
        )])
        .await;
    // The first run is refused after a second, the second one is held.
    setup
        .wait_for(id, "the step to run on its session", |detail| {
            let step = row(detail, "build");
            step["status"] == "running" && step["session"].is_object()
        })
        .await;
    let session = session_id(&setup.detail(id).await, "build");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut events = setup.events().await;

    // Only the fallback can announce anything now.
    let change = next_workflow_change(&mut events).await;

    assert_eq!(change["workflow_id"], id);
    let running = setup.detail(id).await;
    let step = row(&running, "build");
    assert_eq!(step["status"], "running", "no status change: {running:#}");
    assert_eq!(step["warning"], fallback_warning("build"));
    assert_eq!(step["failure"], Value::Null);
    assert_eq!(session_id(&running, "build"), session);
    std::fs::write(&release, "").unwrap();

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let step = row(&detail, "build");
    assert_eq!(step["warning"], fallback_warning("build"));
    assert_eq!(step["earlier_sessions"], json!([]));
    // The same session, the same command without the variant (`--auto`
    // kept), the same prompt on stdin.
    assert_eq!(session_id(&detail, "build"), session);
    let text = deliverable(&detail, "build");
    assert!(
        text.starts_with(&format!(
            "args: run --standalone --session {session} --format json --model p/m-build --auto\n"
        )),
        "{text}"
    );
    assert!(
        step_part(&text).starts_with("Build it. FAKE_NO_VARIANT"),
        "{text}"
    );
    // One session, one reply: nothing of the refused run is in the Archive.
    let (_, raw) = setup.get(&format!("/api/workflows/{id}")).await;
    let stats = &row(&raw, "build")["stats"];
    assert_eq!(stats["by_model"][0]["llm_calls"], 1, "{stats:#}");
}

#[tokio::test]
async fn a_run_that_needs_no_fallback_has_no_warning_and_a_refused_gate_that_falls_back_warns_then_a_clean_refusal_clears_it()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with(
            "draft",
            "opencode",
            "Write the draft.",
            "gate: true",
        )])
        .await;
    let first = setup.waiting(id, "draft").await;
    let session = session_id(&first, "draft");
    assert_eq!(row(&first, "draft")["warning"], Value::Null);
    assert_eq!(echoed_model(&deliverable(&first, "draft")), "p/m-draft#low");

    // A refusal whose run falls back: the same session, no variant.
    let (status, body) = setup.refuse(id, "draft", "FAKE_NO_VARIANT redo").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let fell_back = setup
        .wait_for(id, "the refused gate to wait again", |detail| {
            let step = row(detail, "draft");
            step["status"] == "waiting"
                && step["deliverable"] != row(&first, "draft")["deliverable"]
        })
        .await;
    let step = row(&fell_back, "draft");
    assert_eq!(step["warning"], fallback_warning("draft"));
    assert_eq!(session_id(&fell_back, "draft"), session);
    assert_eq!(echoed_model(&deliverable(&fell_back, "draft")), "p/m-draft");
    assert_eq!(step["failure"], Value::Null);
    assert_eq!(step["earlier_sessions"], json!([]));

    // A refusal whose run keeps its variant: the warning of the last run
    // is cleared with it.
    let (status, body) = setup.refuse(id, "draft", "tighter please").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let clean = setup
        .wait_for(id, "the second refusal to wait again", |detail| {
            let step = row(detail, "draft");
            step["status"] == "waiting"
                && step["deliverable"] != row(&fell_back, "draft")["deliverable"]
        })
        .await;
    assert_eq!(row(&clean, "draft")["warning"], Value::Null);
    assert_eq!(echoed_model(&deliverable(&clean, "draft")), "p/m-draft#low");
    assert_eq!(session_id(&clean, "draft"), session);
}

#[tokio::test]
async fn a_retry_that_needs_no_fallback_clears_the_warning_of_the_failed_run() {
    let setup = Setup::faked().await;
    let (fail_marker, path) = setup.fail_until("effort");
    // Refused with a variant, and failing, until the file exists.
    let prompt = format!(
        "Build it. {fail_marker} FAKE_VARIANT_UNTIL={}",
        path.display()
    );
    let id = setup
        .run(&[step_with("build", "opencode", &prompt, "")])
        .await;
    let failed = setup.finished(id).await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    let step = row(&failed, "build");
    assert_eq!(step["failure"], "exit code 3");
    assert_eq!(step["warning"], fallback_warning("build"));
    std::fs::write(&path, "").unwrap();

    let (status, body) = setup.retry(id, "build").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    let step = row(&detail, "build");
    assert_eq!(step["warning"], Value::Null);
    assert_eq!(
        echoed_model(&deliverable(&detail, "build")),
        "p/m-build#low"
    );
}

#[tokio::test]
async fn a_message_in_other_words_fails_the_step_with_it_and_runs_nothing_again() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with(
            "build",
            "opencode",
            "Build it. FAKE_VARIANT_WORDS",
            "",
        )])
        .await;

    let detail = setup.finished(id).await;

    // A second run, without the variant, would have succeeded.
    assert_eq!(detail["status"], "failed", "{detail:#}");
    let step = row(&detail, "build");
    assert_eq!(step["status"], "failed");
    assert_eq!(step["failure"], "opencode: no such variant: low");
    assert_eq!(step["warning"], Value::Null);
}

#[tokio::test]
async fn an_item_that_falls_back_carries_the_warning_not_its_step_nor_the_other_items() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1 FAKE_NO_VARIANT"), ("t2", &[], "do t2")]);

    let id = setup.run_items_only("opencode", &block, "").await;
    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let t1 = item_row(&detail, "implement", "t1");
    assert_eq!(t1["status"], "done");
    assert_eq!(t1["warning"], fallback_warning("implement"));
    assert_eq!(
        echoed_model(t1["deliverable"].as_str().unwrap()),
        "p/m-implement"
    );
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["warning"], Value::Null);
    assert_eq!(
        echoed_model(t2["deliverable"].as_str().unwrap()),
        "p/m-implement#low"
    );
    assert_eq!(row(&detail, "implement")["warning"], Value::Null);
    assert_eq!(row(&detail, "tickets")["warning"], Value::Null);
    // The session of t1 is the one its first run was given.
    assert!(item_session_id(&detail, "implement", "t1").starts_with("ses_"));
}

#[tokio::test]
async fn a_stop_during_the_second_run_leaves_no_process_and_nothing_changes_afterwards() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with(
            "build",
            "opencode",
            "Build it. FAKE_NO_VARIANT FAKE_HANG",
            "",
        )])
        .await;
    // Only the second run, which carries no variant, hangs.
    let pids = setup.hanging(1).await;
    assert!(pids.iter().all(|pid| is_alive(*pid)));

    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    assert!(pids.iter().all(|pid| !is_alive(*pid)), "{pids:?}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "stopped", "{detail:#}");
    let step = row(&detail, "build");
    assert_eq!(step["status"], "stopped");
    assert_eq!(step["failure"], Value::Null);
    assert_eq!(setup.hung_pids(), pids);
}

#[tokio::test]
async fn a_gate_can_be_refused_several_times_before_it_is_approved() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("draft", "omp", "Write.", "gate: true")])
        .await;
    let mut previous = deliverable(&setup.waiting(id, "draft").await, "draft");

    for comment in ["first comment", "second comment"] {
        let (status, body) = setup.refuse(id, "draft", comment).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        let detail = setup
            .wait_for(id, "the reworked deliverable", |detail| {
                let step = row(detail, "draft");
                step["status"] == "waiting" && step["deliverable"] != json!(previous)
            })
            .await;
        previous = deliverable(&detail, "draft");
        assert!(
            previous.contains(&format!("\nprompt:\n{comment}\nend")),
            "{previous}"
        );
    }

    let (status, _) = setup.approve(id, "draft").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(setup.finished(id).await["status"], "done");
}

#[tokio::test]
async fn a_refused_gate_whose_resume_fails_fails_the_step_and_leaves_its_dependents_pending() {
    for (source, comment) in [
        ("omp", "FAKE_EXIT_3 redo"),
        ("claude-code", "FAKE_EXIT_3 redo"),
    ] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with("draft", source, "Write.", "gate: true"),
                step_with("after", "omp", "Polish.", "needs: [draft]"),
            ])
            .await;
        setup.waiting(id, "draft").await;

        let (status, body) = setup.refuse(id, "draft", comment).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "failed", "{source}: {detail:#}");
        let step = row(&detail, "draft");
        assert_eq!(step["status"], "failed");
        assert_eq!(step["failure"], "exit code 3");
        assert!(at(&step["ended_at"]) >= at(&step["started_at"]));
        assert_eq!(row(&detail, "after")["status"], "pending");
        // A failed step is no longer waiting: it cannot be decided.
        let (status, _) = setup.approve(id, "draft").await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, _) = setup.refuse(id, "draft", "again").await;
        assert_eq!(status, StatusCode::CONFLICT);
    }
}

#[tokio::test]
async fn a_deliverable_that_matches_its_format_is_handed_on_and_one_that_does_not_fails_the_step() {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with("good", source, "do good", "deliverable_format: '^args:'"),
                step_with("after-good", "omp", "do it", "needs: [good]"),
                step_with(
                    "bad",
                    source,
                    "do bad",
                    "deliverable_format: '^Statut : OK'",
                ),
                step_with("after-bad", "omp", "do it", "needs: [bad]"),
            ])
            .await;

        let detail = setup.finished(id).await;

        assert_eq!(detail["status"], "failed", "{source}: {detail:#}");
        assert_eq!(row(&detail, "good")["status"], "done", "{source}");
        assert!(deliverable(&detail, "good").starts_with("args:"));
        assert_eq!(row(&detail, "after-good")["status"], "done", "{source}");
        let bad = row(&detail, "bad");
        assert_eq!(bad["status"], "failed", "{source}");
        let reason = bad["failure"].as_str().unwrap();
        assert!(
            reason.contains("^Statut : OK") && reason.contains("args:"),
            "{source}: {reason}"
        );
        assert!(deliverable(&detail, "bad").starts_with("args:"), "{source}");
        let after = row(&detail, "after-bad");
        assert_eq!(after["status"], "pending", "{source}");
        assert_eq!(after["session"], Value::Null, "{source}");
    }
}

#[tokio::test]
async fn a_gated_step_whose_deliverable_does_not_match_its_format_fails_and_never_waits_for_its_gate()
 {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with(
                    "draft",
                    source,
                    "Write.",
                    "gate: true\ndeliverable_format: '^Statut : OK'",
                ),
                step_with("after", "omp", "Polish.", "needs: [draft]"),
            ])
            .await;

        let detail = setup.finished(id).await;

        assert_eq!(detail["status"], "failed", "{source}: {detail:#}");
        let draft = row(&detail, "draft");
        assert_eq!(draft["status"], "failed", "{source}");
        assert_eq!(draft["waiting_for"], Value::Null, "{source}");
        assert!(draft["failure"].as_str().unwrap().contains("^Statut : OK"));
        assert_eq!(row(&detail, "after")["status"], "pending", "{source}");
        assert_eq!(setup.states(id, "draft"), ["running"], "{source}");
        let (status, _) = setup.approve(id, "draft").await;
        assert_eq!(status, StatusCode::CONFLICT, "{source}");
    }
}

#[tokio::test]
async fn a_refused_gate_whose_resume_adds_no_marked_reply_fails_the_step_instead_of_asking_again() {
    for source in ["omp", "claude-code", "opencode"] {
        // No Reply at all, or a Reply that gives no deliverable.
        for comment in ["FAKE_NO_REPLY redo", "FAKE_UNMARKED redo"] {
            let setup = Setup::faked().await;
            let id = setup
                .run(&[
                    step_with("draft", source, "Write.", "gate: true"),
                    step_with("after", "omp", "Polish.", "needs: [draft]"),
                ])
                .await;
            setup.waiting(id, "draft").await;

            // The resume exits 0 and appends the comment, but no Marked reply.
            let (status, body) = setup.refuse(id, "draft", comment).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

            let detail = setup.finished(id).await;
            assert_eq!(detail["status"], "failed", "{source}: {detail:#}");
            let step = row(&detail, "draft");
            assert_eq!(step["status"], "failed", "{source}: {comment}");
            assert_eq!(step["failure"], NO_NEW_MARKED_REPLY, "{source}: {comment}");
            // The refused deliverable is never handed on.
            assert_eq!(row(&detail, "after")["status"], "pending");
        }
    }
}

#[tokio::test]
async fn a_refused_gate_whose_program_has_gone_fails_the_step() {
    // The resume looks the program up again: a Source that is no longer on
    // PATH fails the step, like a first run.
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("draft", "omp", "Write.", "gate: true")])
        .await;
    setup.waiting(id, "draft").await;
    std::fs::remove_file(setup._temp.path().join("bin/omp")).unwrap();

    let (status, body) = setup.refuse(id, "draft", "redo").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let detail = setup.finished(id).await;
    let step = row(&detail, "draft");
    assert_eq!(step["status"], "failed", "{detail:#}");
    assert!(step["failure"].as_str().unwrap().contains("not found"));
}

#[tokio::test]
async fn deciding_a_gate_answers_404_for_an_unknown_workflow_step_or_malformed_id() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("draft", "omp", "Write.", "gate: true")])
        .await;
    setup.waiting(id, "draft").await;

    for (workflow, step) in [(id + 100, "draft"), (id, "missing"), (id, "DRAFT")] {
        let (status, body) = setup.approve(workflow, step).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "approve {workflow}/{step}: {body}"
        );
        let (status, body) = setup.refuse(workflow, step, "comment").await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "refuse {workflow}/{step}: {body}"
        );
    }
    for segment in ["abc", "-1", "1.5"] {
        for action in ["approve", "refuse"] {
            let (status, _) = setup
                .send(
                    "POST",
                    &format!("/api/workflows/{segment}/steps/draft/{action}"),
                    Some(json!({ "comment": "c" })),
                )
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{action} {segment}");
        }
    }
    // Nothing was decided.
    assert_eq!(row(&setup.detail(id).await, "draft")["status"], "waiting");
}

#[tokio::test]
async fn deciding_a_step_that_is_not_waiting_answers_409() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("slow", "omp", "do slow FAKE_SLEEP", ""),
            step_with("gated", "omp", "do gated", "needs: [slow]\ngate: true"),
        ])
        .await;
    // `slow` is running, `gated` pending.
    setup
        .wait_for(id, "slow to run", |detail| {
            row(detail, "slow")["status"] == "running"
        })
        .await;
    for step in ["slow", "gated"] {
        let (status, body) = setup.approve(id, step).await;
        assert_eq!(status, StatusCode::CONFLICT, "approve {step}: {body}");
        let (status, body) = setup.refuse(id, step, "comment").await;
        assert_eq!(status, StatusCode::CONFLICT, "refuse {step}: {body}");
    }

    // Done after approval: decided once.
    setup.waiting(id, "gated").await;
    let (status, _) = setup.approve(id, "gated").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    for step in ["slow", "gated"] {
        let (status, _) = setup.approve(id, step).await;
        assert_eq!(status, StatusCode::CONFLICT, "approve again {step}");
        let (status, _) = setup.refuse(id, step, "comment").await;
        assert_eq!(status, StatusCode::CONFLICT, "refuse again {step}");
    }
}

#[tokio::test]
async fn an_empty_or_blank_refusal_comment_answers_400_and_the_step_keeps_waiting() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("draft", "omp", "Write.", "gate: true")])
        .await;
    setup.waiting(id, "draft").await;

    for comment in ["", "   ", "\n\t \n"] {
        let (status, body) = setup.refuse(id, "draft", comment).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{comment:?}: {body}");
        assert!(!body.is_empty());
    }

    let detail = setup.detail(id).await;
    assert_eq!(row(&detail, "draft")["status"], "waiting");
    // Approving still works: nothing was consumed.
    let (status, _) = setup.approve(id, "draft").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(setup.finished(id).await["status"], "done");
}

#[tokio::test]
async fn a_refusal_comment_is_trimmed_before_it_reaches_the_session() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("draft", "claude-code", "Write.", "gate: true")])
        .await;
    setup.waiting(id, "draft").await;

    let (status, _) = setup
        .refuse(id, "draft", "  Fix the title.\nAnd the intro.  \n")
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let detail = setup
        .wait_for(id, "the reworked deliverable", |detail| {
            deliverable_contains(detail, "draft", "Fix the title.")
        })
        .await;
    assert!(
        deliverable(&detail, "draft").ends_with("\nprompt:\nFix the title.\nAnd the intro.\nend"),
        "{}",
        deliverable(&detail, "draft")
    );
}

fn deliverable_contains(detail: &Value, id: &str, text: &str) -> bool {
    row(detail, id)["deliverable"]
        .as_str()
        .is_some_and(|deliverable| deliverable.contains(text))
}

#[tokio::test]
async fn approving_or_refusing_sends_a_workflow_change_event_per_change() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("only", "omp", "do it", "gate: true")])
        .await;
    setup.waiting(id, "only").await;
    let mut events = setup.events().await;

    let (status, _) = setup.approve(id, "only").await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    assert_eq!(
        next_event(&mut events).await,
        (
            "workflow-change".to_string(),
            json!({ "workflow_id": id, "project_id": setup.project_id })
        )
    );
}

// --- Stop, `serve` shutdown and Workflows left in progress (ticket #104).

/// Whether the process `pid` still exists.
fn is_alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

impl Setup {
    async fn stop(&self, id: i64) -> (StatusCode, String) {
        self.send("POST", &format!("/api/workflows/{id}/stop"), None)
            .await
    }

    /// The pids the hanging fakes recorded so far, sorted.
    fn hung_pids(&self) -> Vec<i32> {
        let mut pids: Vec<i32> = std::fs::read_dir(&self.pids)
            .map(|entries| {
                entries
                    .map(|entry| {
                        entry
                            .unwrap()
                            .file_name()
                            .to_str()
                            .unwrap()
                            .parse()
                            .unwrap()
                    })
                    .collect()
            })
            .unwrap_or_default();
        pids.sort_unstable();
        pids
    }

    /// Waits until `count` hanging fakes recorded their pid, and returns them.
    async fn hanging(&self, count: usize) -> Vec<i32> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let pids = self.hung_pids();
            if pids.len() == count {
                return pids;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {count} hanging fakes, got {pids:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The Workflow once it is `stopped`.
    async fn stopped(&self, id: i64) -> Value {
        self.wait_for(id, "the workflow to be stopped", |detail| {
            detail["status"] == "stopped"
        })
        .await
    }
}

#[tokio::test]
async fn stop_kills_the_running_step_and_marks_running_and_waiting_steps_stopped_but_not_pending_ones()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with("hang", source, "do it FAKE_HANG", ""),
                step_with("after", "omp", "do after", "needs: [hang]"),
                step_with("draft", "omp", "Write.", "gate: true"),
            ])
            .await;
        let pids = setup.hanging(1).await;
        setup.waiting(id, "draft").await;
        assert!(pids.iter().all(|pid| is_alive(*pid)), "{source}");

        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");

        // The process is gone when the answer comes.
        assert!(pids.iter().all(|pid| !is_alive(*pid)), "{source}: {pids:?}");
        let detail = setup.detail(id).await;
        assert_eq!(detail["status"], "stopped", "{source}: {detail:#}");
        assert_eq!(detail["stop_reason"], "user");
        assert!(at(&detail["ended_at"]) >= at(&detail["started_at"]));
        for stopped in ["hang", "draft"] {
            let step = row(&detail, stopped);
            assert_eq!(step["status"], "stopped", "{source}: {stopped}");
            assert!(at(&step["ended_at"]) >= at(&step["started_at"]));
        }
        let after = row(&detail, "after");
        assert_eq!(after["status"], "pending");
        assert_eq!(after["started_at"], Value::Null);
        assert_eq!(after["ended_at"], Value::Null);

        // Nothing starts later, whatever the killed process reports.
        tokio::time::sleep(Duration::from_millis(400)).await;
        let detail = setup.detail(id).await;
        assert_eq!(row(&detail, "after")["status"], "pending", "{source}");
        assert_eq!(setup.hung_pids(), pids, "{source}");
        // A gate of a stopped Workflow cannot be decided any more.
        let (status, _) = setup.approve(id, "draft").await;
        assert_eq!(status, StatusCode::CONFLICT, "{source}");
    }
}

#[tokio::test]
async fn stop_kills_a_process_that_ignores_sigterm_after_the_grace() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("stubborn", "omp", "do it FAKE_STUBBORN", "")])
        .await;
    let pids = setup.hanging(1).await;

    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    assert!(pids.iter().all(|pid| !is_alive(*pid)), "{pids:?}");
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "stopped");
    assert_eq!(row(&detail, "stubborn")["status"], "stopped");
}

#[tokio::test]
async fn a_step_that_ends_right_after_the_stop_does_not_start_the_next_one() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("slow", "omp", "do slow FAKE_SLEEP", ""),
            step_with("next", "omp", "do next", "needs: [slow]"),
        ])
        .await;
    setup
        .wait_for(id, "slow to run", |detail| {
            row(detail, "slow")["status"] == "running"
        })
        .await;

    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // Longer than the step's sleep: its exit, or a delivery, has come.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "stopped", "{detail:#}");
    assert_eq!(row(&detail, "slow")["status"], "stopped");
    assert_eq!(row(&detail, "next")["status"], "pending");
}

#[tokio::test]
async fn stopping_a_workflow_that_is_over_or_unknown_answers_409_or_404() {
    let setup = Setup::faked().await;
    // One Workflow done, one failed (a step exits with code 3), one stopped.
    let done = setup.run(&[step_with("only", "omp", "do it", "")]).await;
    assert_eq!(setup.finished(done).await["status"], "done");
    let failed = setup
        .run(&[step_with("only", "omp", "do it FAKE_EXIT_3", "")])
        .await;
    assert_eq!(setup.finished(failed).await["status"], "failed");
    let stopped = setup
        .run(&[step_with("only", "omp", "do it FAKE_HANG", "")])
        .await;
    setup.hanging(1).await;
    assert_eq!(setup.stop(stopped).await.0, StatusCode::NO_CONTENT);

    for (name, id) in [("done", done), ("failed", failed), ("stopped", stopped)] {
        let before = setup.detail(id).await;
        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::CONFLICT, "{name}: {body}");
        assert!(!body.is_empty());
        // Nothing changed: the reason and the end date stay.
        assert_eq!(setup.detail(id).await, before, "{name}");
    }
    assert_eq!(setup.detail(stopped).await["stop_reason"], "user");

    for segment in [(stopped + 100).to_string(), "abc".into(), "-1".into()] {
        let (status, _) = setup
            .send("POST", &format!("/api/workflows/{segment}/stop"), None)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{segment}");
    }
}

#[tokio::test]
async fn stopping_sends_a_workflow_change_event() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("hang", "omp", "do it FAKE_HANG", "")])
        .await;
    setup.hanging(1).await;
    let mut events = setup.events().await;

    let (status, _) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    assert_eq!(
        next_event(&mut events).await,
        (
            "workflow-change".to_string(),
            json!({ "workflow_id": id, "project_id": setup.project_id })
        )
    );
}

/// Records a Workflow of `statuses` (step id, status) in the Archive as a
/// previous `serve` left it, its steps of omp, and returns its id.
fn seed_workflow(
    conn: &mut rusqlite::Connection,
    project_id: i64,
    name: &str,
    statuses: &[(&str, encordia_core::execution::StepStatus)],
    interactive: &[&str],
    ended: bool,
) -> i64 {
    use encordia_core::execution::{StepStatus, UnitState};
    // Each step needs the one before: a pending step cannot start while the
    // one before it is not done.
    let steps: Vec<String> = statuses
        .iter()
        .enumerate()
        .map(|(index, (id, _))| {
            let needs = match index {
                0 => String::new(),
                _ => format!("needs: [{}]", statuses[index - 1].0),
            };
            let step = step_with(id, "omp", "do it", &needs);
            match interactive.contains(id) {
                true => step.replace("interactive: false", "interactive: true"),
                false => step,
            }
        })
        .collect();
    let now = "2026-09-20T09:00:00Z".parse().unwrap();
    let id = archive::create_workflow(
        conn,
        &archive::NewWorkflow {
            includes: Default::default(),
            project_id,
            template_name: "flow".to_string(),
            template_text: template_of(&steps),
            name: name.to_string(),
            cwd: "/tmp".to_string(),
            workflow_inputs: Default::default(),
            start: None,
            steps: statuses
                .iter()
                .map(|(id, _)| archive::NewWorkflowStep {
                    step_id: id.to_string(),
                    source: "omp".to_string(),
                    input: None,
                })
                .collect(),
        },
        now,
    )
    .unwrap();
    let last_recorded = statuses
        .iter()
        .rposition(|(_, status)| *status != StepStatus::Pending)
        .unwrap_or(usize::MAX);
    for (index, (step_id, status)) in statuses.iter().enumerate() {
        if *status == StepStatus::Pending {
            continue;
        }
        archive::update_workflow_step(
            conn,
            &archive::StepUpdate {
                workflow_id: id,
                step_id: step_id.to_string(),
                status: *status,
                session_id: None,
                deliverable: None,
                failure: None,
                workflow_ends: ended && index == last_recorded,
                taken_over: false,
                retried: false,
                item: None,
                diff: archive::DiffUpdate::default(),
                freeze: Vec::new(),
                // What the engine writes for the status it left it in.
                state: match status {
                    StepStatus::Running => Some(UnitState::Running),
                    StepStatus::Waiting if interactive.contains(step_id) => Some(UnitState::User),
                    StepStatus::Waiting => Some(UnitState::Gate),
                    StepStatus::Stopped => Some(UnitState::Stopped),
                    _ => None,
                },
                clears_warning: false,
            },
            now,
        )
        .unwrap();
    }
    id
}

#[tokio::test]
async fn workflows_left_in_progress_are_stopped_with_reason_serve_when_the_engine_starts() {
    use encordia_core::execution::StepStatus::{
        self, Done, Failed, Pending, Running, Stopped, Waiting,
    };
    let ids = std::cell::RefCell::new(Vec::new());
    let setup = Setup::faked_after(|conn, project| {
        let mut seed = |name: &str, statuses: &[(&str, StepStatus)], ended| {
            ids.borrow_mut()
                .push(seed_workflow(conn, project, name, statuses, &[], ended));
        };
        // In progress: a running step; only a waiting gate; nothing started.
        seed(
            "running",
            &[("a", Done), ("b", Running), ("c", Pending)],
            false,
        );
        seed("waiting", &[("a", Waiting), ("b", Pending)], false);
        seed("never started", &[("a", Pending), ("b", Pending)], false);
        // Over: done, failed, stopped by the user.
        seed("done", &[("a", Done), ("b", Done)], true);
        seed("failed", &[("a", Failed), ("b", Pending)], true);
        seed("user", &[("a", Stopped), ("b", Pending)], true);
        conn.execute(
            "UPDATE workflows SET stop_reason = 'user' WHERE name = 'user'",
            [],
        )
        .unwrap();
        // In progress: a step waiting for the user in its Terminal, which
        // the previous `serve` took with it.
        let talking = seed_workflow(
            conn,
            project,
            "talking",
            &[("talk", Waiting), ("b", Pending)],
            &["talk"],
            false,
        );
        ids.borrow_mut().push(talking);
    })
    .await;
    let ids = ids.into_inner();
    let (running, waiting, never, done, failed, user, talking) =
        (ids[0], ids[1], ids[2], ids[3], ids[4], ids[5], ids[6]);

    let detail = setup.stopped(running).await;
    assert_eq!(detail["stop_reason"], "serve");
    assert!(at(&detail["ended_at"]) >= at(&detail["started_at"]));
    assert_eq!(row(&detail, "a")["status"], "done");
    assert_eq!(row(&detail, "b")["status"], "stopped");
    assert!(row(&detail, "b")["ended_at"].as_str().is_some());
    assert_eq!(row(&detail, "c")["status"], "pending");
    assert_eq!(row(&detail, "c")["ended_at"], Value::Null);

    let detail = setup.stopped(waiting).await;
    assert_eq!(detail["stop_reason"], "serve");
    assert!(detail["ended_at"].as_str().is_some());
    assert_eq!(row(&detail, "a")["status"], "stopped");
    assert!(row(&detail, "a")["ended_at"].as_str().is_some());
    assert_eq!(row(&detail, "b")["status"], "pending");

    let detail = setup.stopped(talking).await;
    assert_eq!(detail["stop_reason"], "serve");
    assert!(detail["ended_at"].as_str().is_some());
    assert_eq!(row(&detail, "talk")["status"], "stopped");
    assert!(row(&detail, "talk")["ended_at"].as_str().is_some());
    assert_eq!(row(&detail, "talk")["terminal"], Value::Null);
    assert_eq!(row(&detail, "b")["status"], "pending");

    let detail = setup.stopped(never).await;
    assert_eq!(detail["stop_reason"], "serve");
    assert_eq!(row(&detail, "a")["status"], "pending");

    // The Workflows that were over are left as they were.
    for (id, status, reason) in [
        (done, "done", Value::Null),
        (failed, "failed", Value::Null),
        (user, "stopped", json!("user")),
    ] {
        let detail = setup.detail(id).await;
        assert_eq!(detail["status"], status);
        assert_eq!(detail["stop_reason"], reason);
    }

    // Nothing runs them: a gate cannot be decided, a stop has no effect.
    let (status, _) = setup.approve(waiting, "a").await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = setup.stop(running).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn serves_shutdown_kills_every_running_step_and_stops_every_unfinished_workflow_with_reason_serve()
 {
    let mut setup = Setup::faked().await;
    let done = setup.run(&[step_with("only", "omp", "do it", "")]).await;
    assert_eq!(setup.finished(done).await["status"], "done");
    let running = setup
        .run(&[
            step_with("hang", "omp", "do it FAKE_HANG", ""),
            step_with("after", "omp", "do after", "needs: [hang]"),
        ])
        .await;
    let waiting = setup
        .run(&[step_with("draft", "claude-code", "Write.", "gate: true")])
        .await;
    let pids = setup.hanging(1).await;
    setup.waiting(waiting, "draft").await;

    setup.shutdown.send(true).unwrap();
    // `serve` returns only once no Source process is left.
    tokio::time::timeout(Duration::from_secs(10), &mut setup.serving)
        .await
        .expect("serve returns within 10 seconds")
        .unwrap()
        .unwrap();

    assert!(pids.iter().all(|pid| !is_alive(*pid)), "{pids:?}");
    let detail = setup.detail(running).await;
    assert_eq!(detail["status"], "stopped", "{detail:#}");
    assert_eq!(detail["stop_reason"], "serve");
    assert!(at(&detail["ended_at"]) >= at(&detail["started_at"]));
    assert_eq!(row(&detail, "hang")["status"], "stopped");
    assert_eq!(row(&detail, "after")["status"], "pending");
    let detail = setup.detail(waiting).await;
    assert_eq!(detail["status"], "stopped");
    assert_eq!(detail["stop_reason"], "serve");
    assert_eq!(row(&detail, "draft")["status"], "stopped");
    // A Workflow that was over stays as it was.
    let detail = setup.detail(done).await;
    assert_eq!(detail["status"], "done");
    assert_eq!(detail["stop_reason"], Value::Null);
}

// --- What each step offers (ticket #112).

/// The status and the `waiting_for` / `can_take_over` / `taken_over_at` /
/// `terminal` of step `id`, as one JSON object.
fn offers(detail: &Value, id: &str) -> Value {
    let step = row(detail, id);
    json!({
        "status": step["status"],
        "waiting_for": step["waiting_for"],
        "can_take_over": step["can_take_over"],
        "taken_over_at": step["taken_over_at"],
        "terminal": step["terminal"],
    })
}

/// The Workflows of [`Setup::in_progress_fixture`], by name: the ids of the
/// projects and of the Workflows the tests below read back.
struct InProgress {
    project: i64,
    other: i64,
    ids: std::collections::HashMap<&'static str, i64>,
}

impl InProgress {
    fn id(&self, name: &str) -> i64 {
        self.ids[name]
    }
}

impl Setup {
    /// Declares a project at `<temp>/<name>` and returns its id.
    async fn declare_project(&self, name: &str) -> i64 {
        let root = self._temp.path().join(name);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let (status, text) = self
            .send(
                "POST",
                "/api/projects",
                Some(json!({ "path": root.to_str().unwrap() })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        json_of(&text)["id"].as_i64().unwrap()
    }

    /// Records, now that the engine runs (which does not know it), a
    /// Workflow of `statuses` in `project` and returns its id: see
    /// [`seed_workflow`]. `stopped` is the stop reason it carries.
    fn seed_in(
        &self,
        project: i64,
        name: &str,
        statuses: &[(&str, encordia_core::execution::StepStatus)],
        interactive: &[&str],
        stopped: Option<&str>,
    ) -> i64 {
        let mut conn = archive::open(&self.db_path).unwrap();
        let ended = stopped.is_some();
        let id = seed_workflow(&mut conn, project, name, statuses, interactive, ended);
        if let Some(reason) = stopped {
            conn.execute(
                "UPDATE workflows SET stop_reason = ?2 WHERE id = ?1",
                rusqlite::params![id, reason],
            )
            .unwrap();
        }
        id
    }

    /// A repeated step `build` over the items of `plan`, of which `t1` runs
    /// and `t2` waits, in `project`.
    fn seed_items(&self, project: i64, name: &str) -> i64 {
        use encordia_core::execution::StepStatus;
        let mut conn = archive::open(&self.db_path).unwrap();
        let steps = [
            step("plan", ""),
            step("build", "for_each: plan\nparallel: true"),
        ];
        let now = "2026-09-20T09:00:00Z".parse().unwrap();
        let id = archive::create_workflow(
            &mut conn,
            &archive::NewWorkflow {
                includes: Default::default(),
                project_id: project,
                template_name: "flow".to_string(),
                template_text: template_of(&steps),
                name: name.to_string(),
                cwd: "/tmp".to_string(),
                workflow_inputs: Default::default(),
                start: None,
                steps: ["plan", "build"]
                    .map(|step_id| archive::NewWorkflowStep {
                        step_id: step_id.to_string(),
                        source: "omp".to_string(),
                        input: None,
                    })
                    .to_vec(),
            },
            now,
        )
        .unwrap();
        let update = |step_id: &str, status: StepStatus, item: Option<archive::ItemUpdate>| {
            archive::StepUpdate {
                workflow_id: id,
                step_id: step_id.to_string(),
                status,
                session_id: None,
                deliverable: None,
                failure: None,
                workflow_ends: false,
                taken_over: false,
                retried: false,
                item,
                diff: archive::DiffUpdate::default(),
                freeze: Vec::new(),
                state: None,
                clears_warning: false,
            }
        };
        let item_update = |item_id: &str, status: StepStatus| archive::ItemUpdate {
            item_id: item_id.to_string(),
            status,
            session_id: None,
            deliverable: None,
            failure: None,
            taken_over: false,
            retried: false,
            worktree: None,
            merge: None,
            conflict: None,
            diff: archive::DiffUpdate::default(),
        };
        let mut planned = update("plan", StepStatus::Done, None);
        planned.freeze = vec![archive::ItemsToFreeze {
            step_id: "build".to_string(),
            items: ["t1", "t2"]
                .map(|item| encordia_core::workflow::Item {
                    id: item.to_string(),
                    needs: Vec::new(),
                    prompt: "Do it.".to_string(),
                })
                .to_vec(),
        }];
        let changes = [
            planned,
            update(
                "build",
                StepStatus::Running,
                Some(item_update("t1", StepStatus::Running)),
            ),
            update(
                "build",
                StepStatus::Waiting,
                Some(item_update("t2", StepStatus::Waiting)),
            ),
        ];
        for change in changes {
            archive::update_workflow_step(&mut conn, &change, now).unwrap();
        }
        id
    }

    /// Two visible projects (the declared one and `other`), a hidden one,
    /// and in them Workflows of every status: `gate` really runs and waits
    /// for its gate with a cost, the others are recorded as a previous
    /// `serve` would have left them. Launched in this order, which is the
    /// order of their ids.
    async fn in_progress_fixture(&self) -> InProgress {
        use encordia_core::execution::StepStatus::{Done, Pending, Running, Stopped, Waiting};
        let other = self.declare_project("other").await;
        let hidden = self.declare_project("hidden").await;
        let (status, text) = self
            .send(
                "PATCH",
                &format!("/api/projects/{hidden}"),
                Some(json!({ "hidden": true })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");

        self.write_template(
            "flow",
            &template_of(&[step_with(
                "draft",
                "opencode",
                "do it FAKE_COST=0.25",
                "gate: true",
            )]),
        );
        let gate = self.launch_ok(json!({ "name": "gate" })).await;
        self.waiting(gate, "draft").await;

        let project = self.project_id;
        let running_steps = [("a", Done), ("b", Running), ("c", Pending)];
        let stopped_steps = [("a", Stopped), ("b", Pending)];
        let mut ids = std::collections::HashMap::from([("gate", gate)]);
        ids.insert(
            "running",
            self.seed_in(project, "running", &running_steps, &[], None),
        );
        ids.insert(
            "talking",
            self.seed_in(
                project,
                "talking",
                &[("talk", Waiting), ("b", Pending)],
                &["talk"],
                None,
            ),
        );
        ids.insert(
            "stopped by the user",
            self.seed_in(
                project,
                "stopped by the user",
                &stopped_steps,
                &[],
                Some("user"),
            ),
        );
        ids.insert(
            "stopped by serve",
            self.seed_in(
                project,
                "stopped by serve",
                &stopped_steps,
                &[],
                Some("serve"),
            ),
        );
        ids.insert(
            "done",
            self.seed_in(project, "done", &[("a", Done)], &[], None),
        );
        let cancelled = self.seed_in(project, "cancelled", &stopped_steps, &[], Some("user"));
        archive::cancel_workflow(
            &mut archive::open(&self.db_path).unwrap(),
            cancelled,
            "2026-09-20T09:30:00Z".parse().unwrap(),
            &[],
        )
        .unwrap();
        ids.insert("cancelled", cancelled);
        ids.insert(
            "running elsewhere",
            self.seed_in(other, "running elsewhere", &running_steps, &[], None),
        );
        ids.insert("items", self.seed_items(other, "items"));
        self.seed_in(
            hidden,
            "waiting hidden",
            &[("a", Waiting), ("b", Pending)],
            &[],
            None,
        );
        self.seed_in(hidden, "running hidden", &running_steps, &[], None);
        InProgress {
            project,
            other,
            ids,
        }
    }

    /// The names of the Workflows `GET /api/workflows<query>` lists, in order.
    async fn listed_names(&self, query: &str) -> Vec<String> {
        let (status, body) = self.get(&format!("/api/workflows{query}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body.as_array()
            .unwrap()
            .iter()
            .map(|row| row["name"].as_str().unwrap().to_string())
            .collect()
    }
}

#[tokio::test]
async fn the_workflows_route_lists_waiting_then_running_then_stopped_workflows_of_visible_projects_newest_first()
 {
    let setup = Setup::faked().await;
    setup.in_progress_fixture().await;

    let names = setup.listed_names("?status=running,waiting,stopped").await;

    assert_eq!(
        names,
        [
            "items",
            "talking",
            "gate",
            "running elsewhere",
            "running",
            "stopped by serve",
            "stopped by the user",
        ]
    );
}

#[tokio::test]
async fn without_a_status_the_workflows_route_lists_every_status_and_a_list_keeps_only_the_statuses_it_names()
 {
    let setup = Setup::faked().await;
    setup.in_progress_fixture().await;

    let all = setup.listed_names("").await;
    let over = setup.listed_names("?status=done,cancelled").await;
    let waiting = setup.listed_names("?status=waiting").await;

    // The three groups, then the others together, newest first.
    assert_eq!(
        all,
        [
            "items",
            "talking",
            "gate",
            "running elsewhere",
            "running",
            "stopped by serve",
            "stopped by the user",
            "cancelled",
            "done",
        ]
    );
    assert_eq!(over, ["cancelled", "done"]);
    assert_eq!(waiting, ["items", "talking", "gate"]);
}

#[tokio::test]
async fn an_unknown_status_in_the_workflows_route_answers_400_naming_it() {
    let setup = Setup::new().await;

    for query in ["?status=bogus", "?status=running,bogus", "?status="] {
        let (status, body) = setup
            .send("GET", &format!("/api/workflows{query}"), None)
            .await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        let named = query.rsplit(['=', ',']).next().unwrap();
        assert!(body.contains(&format!("{named:?}")), "{query}: {body}");
    }
}

#[tokio::test]
async fn a_row_of_the_workflows_route_says_where_the_workflow_is_and_what_it_waits_for_or_runs_or_why_it_stopped()
 {
    let setup = Setup::faked().await;
    let fixture = setup.in_progress_fixture().await;

    let (status, rows) = setup.get("/api/workflows").await;

    assert_eq!(status, StatusCode::OK);
    let by_name = |name: &str| -> &Value {
        rows.as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap_or_else(|| panic!("no {name} in {rows:#}"))
    };
    let gate = by_name("gate");
    assert_eq!(gate["id"], fixture.id("gate"));
    assert_eq!(gate["status"], "waiting");
    assert_eq!(gate["template_name"], "flow");
    assert_eq!(
        gate["project"],
        json!({ "id": fixture.project, "name": "repo" })
    );
    assert_eq!(
        gate["waiting"],
        json!([{ "step_id": "draft", "item_id": null, "waiting_for": "gate" }])
    );
    assert_eq!(gate["running"], json!([]));
    assert_eq!(gate["stopped"], Value::Null);
    // The user's Terminal, not a gate.
    assert_eq!(
        by_name("talking")["waiting"],
        json!([{ "step_id": "talk", "item_id": null, "waiting_for": "user" }])
    );
    // A step running; one workflow of another project.
    let running = by_name("running elsewhere");
    assert_eq!(running["status"], "running");
    assert_eq!(
        running["running"],
        json!([{ "step_id": "b", "item_id": null }])
    );
    assert_eq!(running["waiting"], json!([]));
    assert_eq!(
        running["project"],
        json!({ "id": fixture.other, "name": "other" })
    );
    // Units are told apart by their item.
    let items = by_name("items");
    assert_eq!(items["status"], "waiting");
    assert_eq!(
        items["waiting"],
        json!([{ "step_id": "build", "item_id": "t2", "waiting_for": "gate" }])
    );
    assert_eq!(
        items["running"],
        json!([{ "step_id": "build", "item_id": "t1" }])
    );
    // Why and when it stopped.
    for (name, reason) in [
        ("stopped by the user", "user"),
        ("stopped by serve", "serve"),
    ] {
        let stopped = by_name(name);
        assert_eq!(stopped["status"], "stopped", "{name}");
        assert_eq!(
            stopped["stopped"],
            json!({ "reason": reason, "at": "2026-09-20T09:00:00Z" }),
            "{name}"
        );
        assert_eq!(stopped["waiting"], json!([]), "{name}");
        assert_eq!(stopped["running"], json!([]), "{name}");
    }
    assert_eq!(by_name("cancelled")["status"], "cancelled");
    assert_eq!(by_name("done")["status"], "done");
    assert!(
        rows.as_array()
            .unwrap()
            .iter()
            .all(|row| row["project"]["name"] != "hidden"),
        "{rows:#}"
    );
}

#[tokio::test]
async fn the_elapsed_time_and_step_cost_of_a_row_are_those_of_the_workflow_page() {
    let setup = Setup::faked().await;
    let fixture = setup.in_progress_fixture().await;

    let (_, before) = setup.get("/api/workflows").await;
    let mut details = Vec::new();
    for row in before.as_array().unwrap() {
        let id = row["id"].as_i64().unwrap();
        let (status, detail) = setup.get(&format!("/api/workflows/{id}")).await;
        assert_eq!(status, StatusCode::OK);
        details.push((row.clone(), detail));
    }

    for (row, detail) in &details {
        let name = &row["name"];
        let stats = &detail["stats"];
        assert_eq!(row["cost"], stats["cost"], "{name}");
        // A Workflow that has not ended is measured up to now: the page was
        // read after the list, so it cannot be shorter.
        let (listed, page) = (row["elapsed_ms"].as_i64(), stats["elapsed_ms"].as_i64());
        assert!(
            listed.is_some() && listed <= page,
            "{name}: {listed:?} {page:?}"
        );
        if detail["ended_at"].is_string() {
            assert_eq!(listed, page, "{name}");
        }
    }
    // A cost that is really there, not a zero equal to a zero.
    let gate = details
        .iter()
        .find(|(row, _)| row["id"] == fixture.id("gate"))
        .unwrap();
    assert_eq!(gate.0["cost"]["kind"], "recorded", "{:#}", gate.0);
    assert_eq!(gate.0["cost"]["usd"], 0.25, "{:#}", gate.0);
}

#[tokio::test]
async fn the_activity_counts_the_workflows_launched_in_the_period_by_status_hidden_projects_included()
 {
    let setup = Setup::faked().await;
    setup.in_progress_fixture().await;
    // The seeded Workflows were all launched at this second; `gate` just now.
    let launched = "/api/stats?from=2026-09-20T09:00:00Z&to=2026-09-20T09:00:01Z";

    let (status, body) = setup.get(launched).await;

    assert_eq!(status, StatusCode::OK);
    // Ten seeded: `done`; `cancelled`, whose stopped step does not make it
    // `stopped`; and eight in progress, two of them in the hidden project.
    let workflows = &body["workflows"];
    assert_eq!(workflows["launched"], 10, "{workflows}");
    assert_eq!(workflows["done"], 1);
    assert_eq!(workflows["failed"], 0);
    assert_eq!(workflows["cancelled"], 1);
    assert_eq!(workflows["in_progress"], 8);
    // None of the seeded ones costs anything, and none is a Rework.
    assert_eq!(body["rework"]["step_cost"]["usd"], 0.0, "{body}");
    assert_eq!(body["rework"]["cost"]["usd"], 0.0);
    assert_eq!(body["rework"]["share"], Value::Null);

    // `gate` is not in that second: the whole archive has eleven Workflows.
    let (_, everything) = setup
        .get("/api/stats?from=2000-01-01T00:00:00Z&to=2100-01-01T00:00:00Z")
        .await;
    assert_eq!(everything["workflows"]["launched"], 11);
    assert_eq!(everything["workflows"]["in_progress"], 9);
    assert_eq!(everything["rework"]["step_cost"]["usd"], 0.25);
    assert_eq!(everything["rework"]["cost"]["usd"], 0.0);
    assert_eq!(everything["rework"]["share"], 0.0);
}

#[tokio::test]
async fn hiding_a_project_does_not_change_the_workflow_figures_of_the_activity() {
    let setup = Setup::faked().await;
    setup.in_progress_fixture().await;
    let launched = "/api/stats?from=2026-09-20T09:00:00Z&to=2026-09-20T09:00:01Z";
    let (_, with_hidden) = setup.get(launched).await;
    let (_, projects) = setup.get("/api/projects?hidden=1").await;
    let hidden = projects
        .as_array()
        .unwrap()
        .iter()
        .find(|project| project["hidden"] == true)
        .map(|project| project["id"].as_i64().unwrap())
        .expect("a hidden project");

    let (status, text) = setup
        .send(
            "PATCH",
            &format!("/api/projects/{hidden}"),
            Some(json!({ "hidden": false })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (_, shown) = setup.get(launched).await;
    let (_, in_progress) = setup
        .get("/api/workflows?status=running,waiting,stopped")
        .await;

    // The counters, not the times: those of a Workflow that has not ended
    // run up to now.
    for counter in ["launched", "done", "failed", "cancelled", "in_progress"] {
        assert_eq!(
            shown["workflows"][counter], with_hidden["workflows"][counter],
            "{counter}"
        );
    }
    assert_eq!(with_hidden["workflows"]["launched"], 10);
    assert_eq!(shown["rework"], with_hidden["rework"]);
    // The lists do follow the flag.
    assert!(
        in_progress
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["project"]["name"] == "hidden"),
        "{in_progress:#}"
    );
}

#[tokio::test]
async fn a_step_row_says_what_it_waits_for_and_whether_it_can_be_taken_over() {
    // Claude Code is missing, oh-my-pi is faked.
    let setup = Setup::with_fakes(false, true).await;
    let id = setup
        .run(&[
            step_with("draft", "omp", "Write.", "gate: true"),
            step_with("after", "omp", "do after", "needs: [draft]"),
            step_with("fine", "omp", "do fine", ""),
            step_with("no-session", "claude-code", "do it", ""),
            step_with("no-reply", "omp", "do it FAKE_NO_REPLY", ""),
        ])
        .await;
    let detail = setup
        .wait_for(id, "the steps to settle", |detail| {
            row(detail, "draft")["status"] == "waiting"
                && row(detail, "fine")["status"] == "done"
                && row(detail, "no-session")["status"] == "failed"
                && row(detail, "no-reply")["status"] == "failed"
        })
        .await;

    // Waiting for its gate, with a session: can be taken over.
    assert_eq!(
        offers(&detail, "draft"),
        json!({
            "status": "waiting", "waiting_for": "gate", "can_take_over": true,
            "taken_over_at": null, "terminal": null
        })
    );
    // Not waiting: nothing to wait for, nothing to take over.
    for (step, status) in [("fine", "done"), ("after", "pending")] {
        assert_eq!(
            offers(&detail, step),
            json!({
                "status": status, "waiting_for": null, "can_take_over": false,
                "taken_over_at": null, "terminal": null
            }),
            "{step}"
        );
    }
    // Failed: can be taken over only when it has a session.
    assert_eq!(
        offers(&detail, "no-reply"),
        json!({
            "status": "failed", "waiting_for": null, "can_take_over": true,
            "taken_over_at": null, "terminal": null
        })
    );
    assert_eq!(
        offers(&detail, "no-session"),
        json!({
            "status": "failed", "waiting_for": null, "can_take_over": false,
            "taken_over_at": null, "terminal": null
        })
    );

    // Once the Workflow is stopped, nothing can be taken over.
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.stopped(id).await;
    for step in ["draft", "no-reply"] {
        assert_eq!(row(&detail, step)["can_take_over"], false, "{step}");
    }
}

/// `step` of a template made of `steps`, interactive.
fn interactive_step(id: &str) -> String {
    step_with(id, "omp", "talk", "").replace("interactive: false", "interactive: true")
}

impl Setup {
    /// Records in the Archive, now that the engine runs (which does not
    /// know it), a Workflow of `steps` whose step `waiting` is `waiting`
    /// with a session, and `taken_over` when asked; returns its id.
    fn seed_waiting(&self, steps: &[String], waiting: &str, taken_over: bool) -> i64 {
        use encordia_core::execution::StepStatus;
        let mut conn = archive::open(&self.db_path).unwrap();
        let now = "2026-09-20T09:00:00Z".parse().unwrap();
        let ids: Vec<String> = steps
            .iter()
            .map(|text| {
                let line = text.lines().next().unwrap();
                line.trim_start_matches("  - id: ").to_string()
            })
            .collect();
        let id = archive::create_workflow(
            &mut conn,
            &archive::NewWorkflow {
                includes: Default::default(),
                project_id: self.project_id,
                template_name: "flow".to_string(),
                template_text: template_of(steps),
                name: "seeded".to_string(),
                cwd: "/tmp".to_string(),
                workflow_inputs: Default::default(),
                start: None,
                steps: ids
                    .iter()
                    .map(|step_id| archive::NewWorkflowStep {
                        step_id: step_id.clone(),
                        source: "omp".to_string(),
                        input: None,
                    })
                    .collect(),
            },
            now,
        )
        .unwrap();
        archive::update_workflow_step(
            &mut conn,
            &archive::StepUpdate {
                workflow_id: id,
                step_id: waiting.to_string(),
                status: StepStatus::Waiting,
                session_id: Some("a-session".to_string()),
                deliverable: Some("the deliverable".to_string()),
                failure: None,
                workflow_ends: false,
                taken_over: false,
                retried: false,
                item: None,
                diff: archive::DiffUpdate::default(),
                freeze: Vec::new(),
                state: None,
                clears_warning: false,
            },
            now,
        )
        .unwrap();
        if taken_over {
            conn.execute(
                "UPDATE workflow_steps SET taken_over_at = '2026-09-20T09:05:00Z'
                 WHERE workflow_id = ?1 AND step_id = ?2",
                rusqlite::params![id, waiting],
            )
            .unwrap();
        }
        id
    }
}

#[tokio::test]
async fn a_step_waiting_for_the_user_refuses_approve_and_refuse_with_409() {
    let setup = Setup::faked().await;
    // An interactive step waits for the user; so does a gated autonomous
    // step once it was taken over.
    let interactive = setup.seed_waiting(&[interactive_step("talk")], "talk", false);
    let taken_over = setup.seed_waiting(
        &[step_with("draft", "omp", "Write.", "gate: true")],
        "draft",
        true,
    );

    for (id, step) in [(interactive, "talk"), (taken_over, "draft")] {
        let before = setup.detail(id).await;
        let step_row = row(&before, step);
        assert_eq!(step_row["status"], "waiting", "{step}");
        assert_eq!(step_row["waiting_for"], "user", "{step}");
        assert_eq!(step_row["in_step_terminal"], true, "{step}");
        assert_eq!(step_row["can_take_over"], false, "{step}");

        let (status, body) = setup.approve(id, step).await;
        assert_eq!(status, StatusCode::CONFLICT, "approve {step}: {body}");
        assert!(
            body.contains("in its Step terminal"),
            "approve {step}: {body}"
        );
        let (status, body) = setup.refuse(id, step, "comment").await;
        assert_eq!(status, StatusCode::CONFLICT, "refuse {step}: {body}");
        assert!(
            body.contains("in its Step terminal"),
            "refuse {step}: {body}"
        );
        // Nothing changed.
        assert_eq!(setup.detail(id).await, before, "{step}");
    }
    let detail = setup.detail(taken_over).await;
    assert_eq!(
        at(&row(&detail, "draft")["taken_over_at"]),
        "2026-09-20T09:05:00Z"
            .parse::<chrono::DateTime<chrono::Utc>>()
            .unwrap()
    );
}

// --- Interactive steps (ticket #114): the fake interactive Sources run on a
// real PTY (`fixtures/workflow/fake-*-tui.sh`) and write their state file.

/// One interactive step named `id` on `source`, with `extra` lines after
/// its prompt.
fn tui_step(id: &str, source: &str, prompt: &str, extra: &str) -> String {
    step_with(id, source, prompt, extra).replace("interactive: false", "interactive: true")
}

/// The `terminal` of step `id`, the Terminal's id when it has one.
fn terminal_id(detail: &Value, id: &str) -> String {
    row(detail, id)["terminal"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("step {id} has no terminal: {detail:#}"))
        .to_string()
}

fn session_id(detail: &Value, id: &str) -> String {
    row(detail, id)["session"]["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("step {id} has no session: {detail:#}"))
        .to_string()
}

/// The next `workflow-change` event's data, skipping the other events.
async fn next_workflow_change(events: &mut Body) -> Value {
    loop {
        let (name, data) = next_event(events).await;
        if name == "workflow-change" {
            return data;
        }
    }
}

impl Setup {
    /// The Workflow once step `step` is `waiting` with a Terminal and a
    /// session (oh-my-pi's comes with its state file, a moment later).
    async fn waiting_with_terminal(&self, id: i64, step: &str) -> Value {
        self.wait_for(
            id,
            "the interactive step to wait in its terminal",
            |detail| {
                let step = row(detail, step);
                step["status"] == "waiting"
                    && step["terminal"].is_object()
                    && step["session"].is_object()
            },
        )
        .await
    }

    /// [`Setup::waiting_with_terminal`], or the Workflow once the step
    /// waits for its gate when `gate`.
    async fn waiting_with_terminal_or_gate(&self, id: i64, step: &str, gate: bool) -> Value {
        if gate {
            self.waiting(id, step).await
        } else {
            self.waiting_with_terminal(id, step).await
        }
    }

    async fn terminal(&self, terminal_id: &str) -> Value {
        let (status, body) = self.get(&format!("/api/terminals/{terminal_id}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// Types `line` and Enter into a Terminal, as its user would.
    fn type_line(&self, terminal_id: &str, line: &str) {
        self.terminals
            .input(terminal_id, format!("{line}\n").into_bytes());
    }

    async fn close_terminal(&self, terminal_id: &str) {
        let (status, body) = self
            .send("DELETE", &format!("/api/terminals/{terminal_id}"), None)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }

    /// The Replies of the main agent of a session, once the watch indexed
    /// at least `at_least` of them.
    async fn replies(&self, source: &str, session_id: &str, at_least: usize) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let (status, session) = self
                .get(&format!("/api/sessions/{source}/{session_id}"))
                .await;
            if status == StatusCode::OK {
                let agent = session["session"]["agents"][0]["id"].as_str().unwrap();
                let (_, timeline) = self
                    .get(&format!(
                        "/api/sessions/{source}/{session_id}/agents/{agent}"
                    ))
                    .await;
                let replies: Vec<String> = timeline["timeline"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|entry| entry["kind"] == "reply")
                    .map(|entry| entry["text"].as_str().unwrap().to_string())
                    .collect();
                if replies.len() >= at_least {
                    return replies;
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {at_least} replies of {session_id}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test]
async fn an_interactive_step_opens_in_a_terminal_once_its_needs_are_done_and_the_workflow_waits() {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with("first", "omp", "Write the spec.", ""),
                tui_step("talk", source, "Talk it over.", "needs: [first]"),
                step_with("last", "omp", "Finish.", "needs: [talk]"),
            ])
            .await;

        let detail = setup.waiting_with_terminal(id, "talk").await;

        assert_eq!(detail["status"], "waiting", "{source}: {detail:#}");
        // Opened with its prompt, the step ran until its agent's Reply ended
        // the Agent turn, whatever the Source.
        let states: &[&str] = &["running", "user"];
        assert_eq!(setup.states(id, "talk"), states, "{source}");
        assert_eq!(row(&detail, "first")["status"], "done");
        let talk = row(&detail, "talk");
        assert_eq!(talk["waiting_for"], "user", "{source}");
        assert_eq!(talk["can_take_over"], false, "{source}");
        assert_eq!(talk["deliverable"], Value::Null, "{source}");
        assert_eq!(talk["ended_at"], Value::Null, "{source}");
        assert!(talk["started_at"].as_str().is_some(), "{source}");
        assert_eq!(talk["terminal"]["state"], "running", "{source}");
        assert_eq!(talk["session"]["source"], source);
        let later = row(&detail, "last");
        assert_eq!(later["status"], "pending", "{source}");
        assert_eq!(later["terminal"], Value::Null, "{source}");

        // The Terminal carries the link to its step and runs its session.
        let terminal_id = terminal_id(&detail, "talk");
        let session = session_id(&detail, "talk");
        let terminal = setup.terminal(&terminal_id).await;
        assert_eq!(
            terminal["workflow"],
            json!({ "id": id, "name": detail["name"], "step_id": "talk", "item_id": null }),
            "{source}"
        );
        assert_eq!(terminal["source"], source);
        assert_eq!(terminal["cwd"], setup.repo.to_str().unwrap());
        assert_eq!(terminal["state"], "running");
        assert_eq!(terminal["current_session"], session.as_str(), "{source}");
        let (_, terminals) = setup.get("/api/terminals").await;
        assert_eq!(terminals.as_array().unwrap().len(), 1, "{source}");

        // The Source got the built prompt after `--` and the step's flags
        // for an interactive session (no print flags).
        let replies = setup.replies(source, &session, 1).await;
        let reply = replies.last().unwrap();
        assert!(reply.contains("\n\nTalk it over."), "{reply}");
        assert!(reply.contains("Write the spec."), "{reply}");
        let flags = match source {
            "omp" => "args: --model m-talk --thinking low\ncwd:".to_string(),
            // `mini` on its private server, the session encordia chose,
            // the model with its effort as the variant; the prompt came
            // in its `--prompt=` argument, never `--auto`.
            "opencode" => format!(
                "args: mini --standalone --session {session} --model p/m-talk#low\ncwd:{}",
                setup.repo.display()
            ),
            _ => format!("args: --session-id {session} --model m-talk --effort low\ncwd:"),
        };
        assert!(
            reply.starts_with(&format!("<deliverable>\n{flags}")),
            "{source}: {reply}"
        );

        // Not a Launched session, but still the step's session.
        let (status, archived) = setup
            .get(&format!("/api/sessions/{source}/{session}"))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(archived["launched"], false, "{source}");
        assert_eq!(archived["name"], Value::Null, "{source}");
        assert_eq!(
            archived["workflow"],
            json!({ "id": id, "name": detail["name"], "step_id": "talk", "item_id": null }),
            "{source}"
        );
    }
}

#[tokio::test]
async fn an_independent_autonomous_branch_keeps_running_while_an_interactive_step_waits() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            tui_step("talk", "claude-code", "Talk it over.", ""),
            step_with("other", "omp", "do other FAKE_SLEEP", ""),
            step_with("after", "omp", "do after", "needs: [other]"),
        ])
        .await;

    let detail = setup
        .wait_for(id, "the branch to finish while the step waits", |detail| {
            row(detail, "after")["status"] == "done"
                && row(detail, "talk")["status"] == "waiting"
                && row(detail, "talk")["terminal"].is_object()
        })
        .await;

    assert_eq!(detail["status"], "waiting", "{detail:#}");
    assert_eq!(row(&detail, "talk")["waiting_for"], "user");
    assert_eq!(row(&detail, "other")["status"], "done");
}

#[tokio::test]
async fn when_the_source_exits_the_step_stays_waiting_with_an_exited_terminal_until_it_is_closed() {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[tui_step("talk", source, "Talk it over.", "")])
            .await;
        let detail = setup.waiting_with_terminal(id, "talk").await;
        let terminal_id = terminal_id(&detail, "talk");

        setup.type_line(&terminal_id, "exit 3");

        let detail = setup
            .wait_for(id, "the Terminal to be exited", |detail| {
                row(detail, "talk")["terminal"]["state"] == "exited"
            })
            .await;
        let talk = row(&detail, "talk");
        assert_eq!(talk["status"], "waiting", "{source}");
        assert_eq!(talk["waiting_for"], "user", "{source}");
        assert_eq!(talk["failure"], Value::Null, "{source}");
        assert_eq!(talk["terminal"]["id"], terminal_id.as_str());
        assert_eq!(detail["status"], "waiting", "{source}");
        let terminal = setup.terminal(&terminal_id).await;
        assert_eq!(terminal["state"], "exited");
        assert_eq!(terminal["exit_code"], 3);

        // Closing the Terminal leaves the step waiting, with no Terminal.
        setup.close_terminal(&terminal_id).await;
        let detail = setup
            .wait_for(id, "the Terminal to be closed", |detail| {
                row(detail, "talk")["terminal"].is_null()
            })
            .await;
        assert_eq!(row(&detail, "talk")["status"], "waiting", "{source}");
        assert_eq!(detail["status"], "waiting", "{source}");
    }
}

#[tokio::test]
async fn a_session_change_of_the_terminal_moves_the_step_to_the_new_session() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[tui_step("talk", source, "Talk it over.", "")])
            .await;
        let detail = setup.waiting_with_terminal(id, "talk").await;
        let terminal_id = terminal_id(&detail, "talk");
        let first = session_id(&detail, "talk");

        setup.type_line(&terminal_id, "session");

        let detail = setup
            .wait_for(id, "the step to follow the new session", |detail| {
                // The step can show the new session while still `running`.
                row(detail, "talk")["status"] == "waiting"
                    && row(detail, "talk")["session"]["session_id"]
                        .as_str()
                        .is_some_and(|session| session != first)
            })
            .await;
        let second = session_id(&detail, "talk");
        let terminal = setup.terminal(&terminal_id).await;
        assert_eq!(terminal["current_session"], second.as_str(), "{source}");
        assert_eq!(terminal["previous_sessions"], json!([first]), "{source}");
        assert_eq!(row(&detail, "talk")["status"], "waiting", "{source}");

        // The fake adds a Reply to the session it now has when it is told.
        setup.type_line(&terminal_id, "reply and one more");
        let replies = setup.replies(source, &second, 2).await;
        assert_eq!(replies.last().unwrap(), "and one more", "{source}");
    }
}

#[tokio::test]
async fn an_interactive_step_whose_program_is_missing_fails_with_the_reason_and_opens_no_terminal()
{
    // Claude Code is missing, oh-my-pi is faked.
    let setup = Setup::with_fakes(false, true).await;
    let id = setup
        .run(&[
            tui_step("talk", "claude-code", "Talk it over.", ""),
            step_with("after", "omp", "do after", "needs: [talk]"),
            step_with("independent", "omp", "do independent", ""),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    let talk = row(&detail, "talk");
    assert_eq!(talk["status"], "failed");
    let failure = talk["failure"].as_str().unwrap();
    assert!(
        failure.contains(MISSING_PROGRAM) && failure.contains("not found"),
        "{failure}"
    );
    assert_eq!(talk["terminal"], Value::Null);
    assert_eq!(talk["session"], Value::Null);
    assert_eq!(row(&detail, "after")["status"], "pending");
    assert_eq!(row(&detail, "independent")["status"], "done");
    assert_eq!(setup.get("/api/terminals").await.1, json!([]));
}

#[tokio::test]
async fn an_interactive_step_whose_directory_is_gone_fails_with_the_reason() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("first", "omp", "do first FAKE_SLEEP", ""),
            tui_step("talk", "omp", "Talk it over.", "needs: [first]"),
        ])
        .await;
    // The first step runs in the directory, which goes while it sleeps.
    std::fs::remove_dir_all(&setup.repo).unwrap();

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert_eq!(row(&detail, "first")["status"], "done");
    let talk = row(&detail, "talk");
    assert_eq!(talk["status"], "failed");
    let failure = talk["failure"].as_str().unwrap();
    assert!(
        failure.contains("does not exist") && failure.contains(setup.repo.to_str().unwrap()),
        "{failure}"
    );
    assert_eq!(talk["terminal"], Value::Null);
}

#[tokio::test]
async fn an_interactive_step_on_a_source_serve_does_not_index_answers_422() {
    let setup = Setup::indexing(&[Source::Omp]).await;
    setup.write_template(
        "flow",
        &template_of(&[tui_step("talk", "claude-code", "Talk it over.", "")]),
    );

    let (status, text) = setup.launch(json!({})).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert!(text.contains("claude-code (steps talk)"), "{text}");
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn a_step_terminal_that_opens_exits_and_closes_sends_a_workflow_change_event_each() {
    let setup = Setup::faked().await;
    setup.write_template(
        "flow",
        &template_of(&[tui_step("talk", "claude-code", "Talk it over.", "")]),
    );
    let mut events = setup.events().await;

    let id = setup.launch_ok(json!({})).await;
    let detail = setup.waiting_with_terminal(id, "talk").await;
    let terminal_id = terminal_id(&detail, "talk");

    // Created, running with its Terminal, then its session, then waiting for
    // the user once its agent's Reply ended the Agent turn.
    let change = json!({ "workflow_id": id, "project_id": setup.project_id });
    for _ in 0..4 {
        assert_eq!(next_workflow_change(&mut events).await, change);
    }
    let more = tokio::time::timeout(
        Duration::from_millis(300),
        next_workflow_change(&mut events),
    )
    .await;
    assert!(more.is_err(), "unexpected event {more:?}");

    setup.type_line(&terminal_id, "exit 0");
    assert_eq!(next_workflow_change(&mut events).await, change);
    let more = tokio::time::timeout(
        Duration::from_millis(300),
        next_workflow_change(&mut events),
    )
    .await;
    assert!(more.is_err(), "unexpected event {more:?}");

    setup.close_terminal(&terminal_id).await;
    assert_eq!(next_workflow_change(&mut events).await, change);
    let more = tokio::time::timeout(
        Duration::from_millis(300),
        next_workflow_change(&mut events),
    )
    .await;
    assert!(more.is_err(), "unexpected event {more:?}");
}

// --- Step done (ticket #115): ends an interactive step, hands its last
// Reply on and closes its Terminal.

impl Setup {
    /// `POST /api/workflows/{id}/steps/{step}/done`.
    async fn done(&self, id: i64, step: &str) -> (StatusCode, String) {
        self.send(
            "POST",
            &format!("/api/workflows/{id}/steps/{step}/done"),
            None,
        )
        .await
    }

    /// Whether a message of the fake OpenCode's database holds `text`.
    fn opencode_db_holds(&self, text: &str) -> bool {
        let path = self
            .db_path
            .parent()
            .unwrap()
            .join("home")
            .join(".local")
            .join("share")
            .join("opencode")
            .join("opencode.db");
        let Ok(conn) = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        ) else {
            return false;
        };
        let _ = conn.busy_timeout(Duration::from_secs(5));
        conn.query_row(
            "SELECT count(*) FROM session_message WHERE instr(data, ?1) > 0",
            [text],
            |row| row.get::<_, i64>(0),
        )
        .is_ok_and(|count| count > 0)
    }

    /// Waits until a session file under the fakes' home, or a message of
    /// the fake OpenCode's database, holds `text`: the Source wrote it,
    /// whether or not the watch indexed it yet.
    async fn session_file_holds(&self, text: &str) {
        fn holds(dir: &Path, text: &str) -> bool {
            std::fs::read_dir(dir).is_ok_and(|entries| {
                entries.flatten().any(|entry| {
                    let path = entry.path();
                    if path.is_dir() {
                        holds(&path, text)
                    } else {
                        path.extension().is_some_and(|ext| ext == "jsonl")
                            && std::fs::read_to_string(&path).is_ok_and(|file| file.contains(text))
                    }
                })
            })
        }
        let home = self.db_path.parent().unwrap().join("home");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !holds(&home, text) && !self.opencode_db_holds(text) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {text:?} in a session file"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Waits until process `pid` is gone.
    async fn wait_gone(&self, pid: i32) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while is_alive(pid) {
            assert!(Instant::now() < deadline, "process {pid} is still alive");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test]
async fn step_done_hands_the_last_marked_reply_on_closes_the_terminal_and_the_workflow_goes_on() {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with("first", "omp", "Write the spec.", ""),
                tui_step("talk", source, "Talk it over.", "needs: [first]"),
                step_with("last", "omp", "Finish.", "needs: [talk]"),
            ])
            .await;
        let detail = setup.waiting_with_terminal(id, "talk").await;
        let terminal_id = terminal_id(&detail, "talk");
        let pid = setup.hanging(1).await[0];

        // The user talks on; the click comes as soon as the Source wrote its
        // Reply, so the index it reads is the click's own, not the watch's.
        setup.type_line(&terminal_id, "reply_marked the agreed plan");
        setup.session_file_holds("the agreed plan").await;
        let (status, body) = setup.done(id, "talk").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");

        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        let talk = row(&detail, "talk");
        assert_eq!(talk["status"], "done", "{source}");
        assert_eq!(talk["waiting_for"], Value::Null, "{source}");
        assert_eq!(talk["deliverable"], "the agreed plan", "{source}");
        assert!(at(&talk["ended_at"]) >= at(&talk["started_at"]));
        // The next step's prompt holds that Reply, and started after it.
        let last = deliverable(&detail, "last");
        assert!(
            last.contains("### talk\n\nthe agreed plan"),
            "{source}: {last}"
        );
        assert!(at(&row(&detail, "last")["started_at"]) >= at(&talk["ended_at"]));

        // The Terminal is closed and its process gone.
        let detail = setup
            .wait_for(id, "the Terminal to be closed", |detail| {
                row(detail, "talk")["terminal"].is_null()
            })
            .await;
        assert_eq!(detail["status"], "done", "{source}");
        setup.wait_gone(pid).await;
        assert_eq!(setup.get("/api/terminals").await.1, json!([]), "{source}");
    }
}

#[tokio::test]
async fn step_done_on_a_deliverable_that_does_not_match_the_format_answers_409_and_ends_with_a_matching_one()
 {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                tui_step(
                    "talk",
                    source,
                    "Talk it over.",
                    "deliverable_format: '^Statut : OK'",
                ),
                step_with("last", "omp", "Finish.", "needs: [talk]"),
            ])
            .await;
        let detail = setup.waiting_with_terminal(id, "talk").await;
        let terminal_id = terminal_id(&detail, "talk");

        setup.type_line(&terminal_id, "reply_marked just chatting");
        setup.session_file_holds("just chatting").await;
        let (status, body) = setup.done(id, "talk").await;

        assert_eq!(status, StatusCode::CONFLICT, "{source}: {body}");
        assert!(
            body.contains("^Statut : OK") && body.contains("just chatting"),
            "{source}: {body}"
        );
        let still = setup.detail(id).await;
        let talk = row(&still, "talk");
        assert_ne!(talk["status"], "done", "{source}");
        assert_ne!(talk["status"], "failed", "{source}");
        assert_eq!(talk["terminal"]["id"], terminal_id.as_str(), "{source}");
        assert_eq!(row(&still, "last")["status"], "pending", "{source}");

        setup.type_line(&terminal_id, "reply_marked Statut : OK — agreed");
        setup.session_file_holds("Statut : OK — agreed").await;
        let (status, body) = setup.done(id, "talk").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        assert_eq!(
            row(&detail, "talk")["deliverable"],
            "Statut : OK — agreed",
            "{source}"
        );
    }
}

#[tokio::test]
async fn step_done_without_a_marked_reply_answers_409_and_the_step_goes_on_waiting_then_ends_with_a_later_marked_reply()
 {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[tui_step("talk", source, "FAKE_NO_REPLY talk", "")])
            .await;
        let detail = setup.in_step_terminal(id, "talk").await;
        let terminal_id = terminal_id(&detail, "talk");
        // Claude Code's session is known when its Terminal opens, before it
        // wrote the session file: wait for the file (the user turn alone),
        // or the 409 would be "session not found in the Archive".
        setup.session_file_holds("FAKE_NO_REPLY talk").await;

        let (status, body) = setup.done(id, "talk").await;

        assert_eq!(status, StatusCode::CONFLICT, "{source}: {body}");
        assert!(body.contains(ASK_FOR_DELIVERABLE), "{source}: {body}");
        let still = setup.detail(id).await;
        let talk = row(&still, "talk");
        // The agent never handed back: its step is `running`.
        let status = "running";
        assert_eq!(talk["status"], status, "{source}");
        assert_eq!(talk["terminal"]["id"], terminal_id.as_str(), "{source}");
        assert_eq!(talk["terminal"]["state"], "running", "{source}");

        // The user goes on talking: the agent answers, the step can end.
        setup.type_line(&terminal_id, "reply_marked now there is one");
        setup.session_file_holds("now there is one").await;
        let (status, body) = setup.done(id, "talk").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let detail = setup.finished(id).await;
        assert_eq!(
            row(&detail, "talk")["deliverable"],
            "now there is one",
            "{source}"
        );
    }
}

#[tokio::test]
async fn step_done_hands_on_the_last_marked_reply_even_when_unmarked_replies_follow_it() {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                tui_step("talk", source, "Talk it over.", ""),
                step_with("last", "omp", "Finish.", "needs: [talk]"),
            ])
            .await;
        let detail = setup.waiting_with_terminal(id, "talk").await;
        let terminal_id = terminal_id(&detail, "talk");

        // The agent gives its deliverable, then the talk goes on: a Reply
        // that is no deliverable must not overwrite it.
        setup.type_line(&terminal_id, "reply_marked the agreed plan");
        setup.type_line(&terminal_id, "reply anything else to add?");
        setup.session_file_holds("anything else to add?").await;
        let (status, body) = setup.done(id, "talk").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");

        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        assert_eq!(
            row(&detail, "talk")["deliverable"],
            "the agreed plan",
            "{source}"
        );
        assert!(
            deliverable(&detail, "last").contains("### talk\n\nthe agreed plan"),
            "{source}"
        );
    }
}

#[tokio::test]
async fn step_done_on_a_session_that_never_marked_a_reply_answers_409_telling_how_and_ends_once_it_did()
 {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        // Its first Reply is there, but gives no deliverable.
        let id = setup
            .run(&[tui_step("talk", source, "FAKE_UNMARKED talk", "")])
            .await;
        let detail = setup.waiting_with_terminal(id, "talk").await;
        let terminal_id = terminal_id(&detail, "talk");
        setup.replies(source, &session_id(&detail, "talk"), 1).await;

        let (status, body) = setup.done(id, "talk").await;

        assert_eq!(status, StatusCode::CONFLICT, "{source}: {body}");
        assert!(body.contains(ASK_FOR_DELIVERABLE), "{source}: {body}");
        let still = setup.detail(id).await;
        let talk = row(&still, "talk");
        assert_eq!(talk["status"], "waiting", "{source}");
        assert_eq!(talk["terminal"]["id"], terminal_id.as_str(), "{source}");

        // A reply that opens the tag and never closes it is no deliverable.
        setup
            .say_raw_file(
                &terminal_id,
                "unclosed",
                "<deliverable>\nMARK4 never closed\n",
                "MARK4",
            )
            .await;
        let (status, body) = setup.done(id, "talk").await;
        assert_eq!(status, StatusCode::CONFLICT, "{source}: {body}");

        // The user asks the agent for its deliverable: the step can end.
        setup.type_line(&terminal_id, "reply_marked now it is marked");
        setup.session_file_holds("now it is marked").await;
        let (status, body) = setup.done(id, "talk").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let detail = setup.finished(id).await;
        assert_eq!(
            row(&detail, "talk")["deliverable"],
            "now it is marked",
            "{source}"
        );
    }
}

#[tokio::test]
async fn step_done_before_the_source_named_its_session_answers_409_and_works_once_it_did() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step("talk", "omp", "FAKE_NO_STATE talk", "")])
        .await;
    let detail = setup
        .wait_for(id, "the step to wait with a Terminal", |detail| {
            row(detail, "talk")["terminal"].is_object()
        })
        .await;
    let terminal_id = terminal_id(&detail, "talk");
    assert_eq!(row(&detail, "talk")["session"], Value::Null);

    let (status, body) = setup.done(id, "talk").await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains("session"), "{body}");
    // Its session is unknown, so no end of turn tells it the agent handed back.
    assert_eq!(setup.detail(id).await["steps"][0]["status"], "running");

    // The Source switches to a session it names: the step can end.
    setup.type_line(&terminal_id, "session");
    setup
        .wait_for(id, "the session to be known", |detail| {
            row(detail, "talk")["session"].is_object()
        })
        .await;
    let (status, body) = setup.done(id, "talk").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert!(
        deliverable(&detail, "talk").starts_with("new session "),
        "{detail:#}"
    );
}

#[tokio::test]
async fn step_done_on_a_session_the_archive_lacks_answers_409_and_a_second_one_meanwhile_answers_409()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step("talk", "claude-code", "FAKE_NO_FILE talk", "")])
        .await;
    // Its agent never handed back: the step is `running`.
    setup.in_terminal_as(id, "talk", "running").await;

    // The first waits for the Archive up to the delay (500 ms here).
    let (first, second) = tokio::join!(setup.done(id, "talk"), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        setup.done(id, "talk").await
    });

    assert_eq!(first.0, StatusCode::CONFLICT, "{}", first.1);
    assert!(first.1.contains("Archive"), "{}", first.1);
    assert_eq!(second.0, StatusCode::CONFLICT, "{}", second.1);
    assert!(second.1.contains("in progress"), "{}", second.1);
    // Nothing is in progress any more, the step is still in its Step terminal.
    let (status, body) = setup.done(id, "talk").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body.contains("Archive"), "{body}");
    let detail = setup.detail(id).await;
    assert_eq!(row(&detail, "talk")["status"], "running");
    assert!(row(&detail, "talk")["terminal"].is_object());
}

#[tokio::test]
async fn a_stop_while_step_done_reads_the_session_wins_and_the_step_done_answers_409() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step("talk", "claude-code", "FAKE_NO_FILE talk", "")])
        .await;
    // Its agent never handed back: the step is `running`.
    setup.in_terminal_as(id, "talk", "running").await;

    // Step done waits for the Archive up to the delay (500 ms here); the
    // Stop comes once a second Step done, sent after it, says the first is
    // in progress.
    let (done, stop) = tokio::join!(setup.done(id, "talk"), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (_, body) = setup.done(id, "talk").await;
            if body.contains("in progress") {
                break;
            }
            assert!(Instant::now() < deadline, "no Step done in progress");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        setup.stop(id).await
    });

    assert_eq!(stop.0, StatusCode::NO_CONTENT, "{}", stop.1);
    // The read that ends after the Stop changes nothing.
    assert_eq!(done.0, StatusCode::CONFLICT, "{}", done.1);
    assert_eq!(done.1, "the step is not in its Step terminal");
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "stopped", "{detail:#}");
    let talk = row(&detail, "talk");
    assert_eq!(talk["status"], "stopped");
    assert_eq!(talk["deliverable"], Value::Null);
    assert_eq!(talk["terminal"], Value::Null);
    assert_eq!(setup.terminal_count().await, 0);
}

#[tokio::test]
async fn step_done_works_after_the_source_exited_and_ends_the_workflow() {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[tui_step("talk", source, "Talk it over.", "")])
            .await;
        let detail = setup.waiting_with_terminal(id, "talk").await;
        setup.type_line(&terminal_id(&detail, "talk"), "exit 0");
        setup
            .wait_for(id, "the Terminal to be exited", |detail| {
                row(detail, "talk")["terminal"]["state"] == "exited"
            })
            .await;

        let (status, body) = setup.done(id, "talk").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");

        let detail = setup
            .wait_for(id, "the workflow to be done", |detail| {
                detail["status"] == "done" && row(detail, "talk")["terminal"].is_null()
            })
            .await;
        let talk = row(&detail, "talk");
        assert!(
            talk["deliverable"]
                .as_str()
                .unwrap()
                .contains("\n\nTalk it over."),
            "{source}: {talk}"
        );
        assert!(detail["ended_at"].is_string(), "{source}");
        assert_eq!(setup.get("/api/terminals").await.1, json!([]), "{source}");
    }
}

#[tokio::test]
async fn step_done_works_after_the_terminal_was_closed() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step("talk", "claude-code", "Talk it over.", "")])
        .await;
    let detail = setup.waiting_with_terminal(id, "talk").await;
    // The Source wrote its session before it is hung up.
    setup
        .replies("claude-code", &session_id(&detail, "talk"), 1)
        .await;
    setup.close_terminal(&terminal_id(&detail, "talk")).await;
    setup
        .wait_for(id, "the Terminal to be closed", |detail| {
            row(detail, "talk")["terminal"].is_null()
        })
        .await;

    let (status, body) = setup.done(id, "talk").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done");
    assert!(
        deliverable(&detail, "talk").contains("\n\nTalk it over."),
        "{detail:#}"
    );
}

#[tokio::test]
async fn step_done_on_a_step_that_does_not_wait_for_the_user_answers_409() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("gated", "omp", "do gated", "gate: true"),
            step_with("after", "omp", "do after", "needs: [gated]"),
            tui_step("talk", "claude-code", "Talk it over.", ""),
        ])
        .await;
    let detail = setup.waiting_with_terminal(id, "talk").await;
    setup.waiting(id, "gated").await;
    // The Source wrote its first Reply, which the click will read.
    setup
        .replies("claude-code", &session_id(&detail, "talk"), 1)
        .await;

    // Waiting for its gate, pending.
    for step in ["gated", "after"] {
        let before = setup.detail(id).await;
        assert_eq!(row(&before, step)["in_step_terminal"], false, "{step}");
        let (status, body) = setup.done(id, step).await;
        assert_eq!(status, StatusCode::CONFLICT, "{step}: {body}");
        assert!(body.contains("in its Step terminal"), "{step}: {body}");
        assert_eq!(setup.detail(id).await, before, "{step}");
    }

    // Done once, then done already.
    let (status, body) = setup.done(id, "talk").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = setup.done(id, "talk").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains("in its Step terminal"), "{body}");
    assert_eq!(row(&setup.detail(id).await, "talk")["status"], "done");
}

#[tokio::test]
async fn step_done_answers_404_for_an_unknown_workflow_step_or_malformed_id() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step("talk", "claude-code", "Talk it over.", "")])
        .await;
    setup.waiting_with_terminal(id, "talk").await;

    for (workflow, step) in [("9999", "talk"), ("abc", "talk"), ("-1", "talk")] {
        let (status, body) = setup
            .send(
                "POST",
                &format!("/api/workflows/{workflow}/steps/{step}/done"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{workflow}: {body}");
    }
    let (status, body) = setup.done(id, "nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(row(&setup.detail(id).await, "talk")["status"], "waiting");
}

#[tokio::test]
async fn step_done_sends_a_workflow_change_event_for_the_step_and_one_for_the_closed_terminal() {
    let setup = Setup::faked().await;
    setup.write_template(
        "flow",
        &template_of(&[tui_step("talk", "claude-code", "Talk it over.", "")]),
    );
    let mut events = setup.events().await;
    let id = setup.launch_ok(json!({})).await;
    let detail = setup.waiting_with_terminal(id, "talk").await;
    setup
        .replies("claude-code", &session_id(&detail, "talk"), 1)
        .await;
    // Created, running with its Terminal, then its session, then waiting for
    // the user once its agent's Reply ended the Agent turn.
    let change = json!({ "workflow_id": id, "project_id": setup.project_id });
    for _ in 0..4 {
        assert_eq!(next_workflow_change(&mut events).await, change);
    }

    let (status, body) = setup.done(id, "talk").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    for _ in 0..2 {
        assert_eq!(next_workflow_change(&mut events).await, change);
    }
    let more = tokio::time::timeout(
        Duration::from_millis(300),
        next_workflow_change(&mut events),
    )
    .await;
    assert!(more.is_err(), "unexpected event {more:?}");
}

// --- Reopen terminal (ticket #116): resumes the session of a step waiting
// for the user, and the step follows a `/clear`.

impl Setup {
    /// `POST /api/workflows/{id}/steps/{step}/reopen`.
    async fn reopen(&self, id: i64, step: &str) -> (StatusCode, String) {
        self.send(
            "POST",
            &format!("/api/workflows/{id}/steps/{step}/reopen"),
            None,
        )
        .await
    }

    /// The Workflow once step `step` has Terminal `terminal_id`, running.
    async fn running_in(&self, id: i64, step: &str, terminal_id: &str) -> Value {
        self.wait_for(id, "the step's Terminal to run", |detail| {
            let terminal = &row(detail, step)["terminal"];
            terminal["id"] == terminal_id && terminal["state"] == "running"
        })
        .await
    }

    /// Types `exit 0` into the step's Terminal and waits until it shows as
    /// exited. The Source wrote its session before, as a resume needs it.
    async fn exit_source(&self, id: i64, step: &str, source: &str) -> String {
        let detail = self.waiting_with_terminal(id, step).await;
        self.replies(source, &session_id(&detail, step), 1).await;
        let terminal_id = terminal_id(&detail, step);
        self.type_line(&terminal_id, "exit 0");
        self.wait_for(id, "the Terminal to be exited", |detail| {
            row(detail, step)["terminal"]["state"] == "exited"
        })
        .await;
        terminal_id
    }
}

/// The flags a resumed `talk` step (`permissions: edits`) must have been
/// started with, as the fake echoes them.
fn resume_flags(source: &str, session: &str) -> String {
    step_resume_flags(source, session, "talk")
}

/// The flags a resumed step `step` (`permissions: edits`) must have been
/// started with, as the fake echoes them.
fn step_resume_flags(source: &str, session: &str, step: &str) -> String {
    if source == "omp" {
        format!("args: --resume={session} --model m-{step} --thinking low --approval-mode write")
    } else {
        format!(
            "args: --resume {session} --model m-{step} --effort low --permission-mode acceptEdits"
        )
    }
}

#[tokio::test]
async fn reopen_resumes_the_same_session_with_the_steps_flags_and_no_prompt_and_a_second_one_starts_nothing()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[tui_step(
                "talk",
                source,
                "Talk it over.",
                "permissions: edits",
            )])
            .await;
        let first = setup.exit_source(id, "talk", source).await;
        let session = session_id(&setup.detail(id).await, "talk");

        let (status, body) = setup.reopen(id, "talk").await;

        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let reopened = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        assert_ne!(reopened, first, "{source}");
        let detail = setup.running_in(id, "talk", &reopened).await;
        let talk = row(&detail, "talk");
        assert_eq!(talk["status"], "waiting", "{source}");
        assert_eq!(talk["waiting_for"], "user", "{source}");
        assert_eq!(session_id(&detail, "talk"), session, "{source}");
        assert_eq!(detail["status"], "waiting", "{source}");
        // The exited Terminal left behind is closed: one Terminal remains,
        // running the same session.
        let (status, _) = setup.get(&format!("/api/terminals/{first}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{source}");
        let (_, terminals) = setup.get("/api/terminals").await;
        assert_eq!(terminals.as_array().unwrap().len(), 1, "{source}");
        let terminal = setup.terminal(&reopened).await;
        assert_eq!(terminal["current_session"], session.as_str(), "{source}");
        assert_eq!(
            terminal["workflow"],
            json!({ "id": id, "name": detail["name"], "step_id": "talk", "item_id": null }),
            "{source}"
        );

        // The resumed Source got the step's flags and no prompt (the fake
        // refuses a resume that has one).
        setup.type_line(&reopened, "args");
        let replies = setup.replies(source, &session, 2).await;
        assert_eq!(
            replies.last().unwrap(),
            &resume_flags(source, &session),
            "{source}"
        );

        // Reopen again while the Source runs: the same Terminal, nothing
        // started (two fakes ever ran: the first and the resume).
        let (status, body) = setup.reopen(id, "talk").await;
        assert_eq!(status, StatusCode::OK, "{source}: {body}");
        assert_eq!(json_of(&body)["terminal_id"], reopened.as_str(), "{source}");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(setup.hung_pids().len(), 2, "{source}");
        let (_, terminals) = setup.get("/api/terminals").await;
        assert_eq!(terminals.as_array().unwrap().len(), 1, "{source}");
        assert_eq!(
            row(&setup.detail(id).await, "talk")["terminal"]["id"],
            reopened.as_str(),
            "{source}"
        );
    }
}

#[tokio::test]
async fn reopen_after_the_terminal_was_closed_starts_a_new_one_announces_it_and_step_done_works() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                tui_step("talk", source, "Talk it over.", "permissions: edits"),
                step_with("last", "omp", "Finish.", "needs: [talk]"),
            ])
            .await;
        let detail = setup.waiting_with_terminal(id, "talk").await;
        let session = session_id(&detail, "talk");
        setup.replies(source, &session, 1).await;
        let first = terminal_id(&detail, "talk");
        setup.close_terminal(&first).await;
        setup
            .wait_for(id, "the Terminal to be closed", |detail| {
                row(detail, "talk")["terminal"].is_null()
            })
            .await;
        let mut events = setup.events().await;

        let (status, body) = setup.reopen(id, "talk").await;

        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let reopened = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        let change = json!({ "workflow_id": id, "project_id": setup.project_id });
        assert_eq!(next_workflow_change(&mut events).await, change, "{source}");
        setup.running_in(id, "talk", &reopened).await;

        // The user talks on in the reopened Terminal and ends the step.
        setup.type_line(&reopened, "reply_marked the plan after the reopen");
        setup.session_file_holds("the plan after the reopen").await;
        let (status, body) = setup.done(id, "talk").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let detail = setup.finished(id).await;
        assert_eq!(
            deliverable(&detail, "talk"),
            "the plan after the reopen",
            "{source}"
        );
        assert!(
            deliverable(&detail, "last").contains("### talk\n\nthe plan after the reopen"),
            "{source}"
        );
        setup
            .wait_for(id, "the Terminal to be closed", |detail| {
                row(detail, "talk")["terminal"].is_null()
            })
            .await;
        assert_eq!(setup.get("/api/terminals").await.1, json!([]), "{source}");
    }
}

#[tokio::test]
async fn reopen_of_a_step_that_does_not_wait_for_the_user_answers_409() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("gated", "omp", "do gated", "gate: true"),
            step_with("after", "omp", "do after", "needs: [gated]"),
            tui_step("talk", "claude-code", "Talk it over.", ""),
        ])
        .await;
    let detail = setup.waiting_with_terminal(id, "talk").await;
    setup.waiting(id, "gated").await;
    setup
        .replies("claude-code", &session_id(&detail, "talk"), 1)
        .await;

    // Waiting for its gate, pending.
    for step in ["gated", "after"] {
        let before = setup.detail(id).await;
        let (status, body) = setup.reopen(id, step).await;
        assert_eq!(status, StatusCode::CONFLICT, "{step}: {body}");
        assert!(body.contains("in its Step terminal"), "{step}: {body}");
        assert_eq!(setup.detail(id).await, before, "{step}");
    }

    // Done, then stopped.
    let (status, body) = setup.done(id, "talk").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = setup.reopen(id, "talk").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains("in its Step terminal"), "{body}");
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = setup.reopen(id, "gated").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(setup.get("/api/terminals").await.1, json!([]));
}

#[tokio::test]
async fn reopen_before_the_source_named_its_session_answers_409() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step("talk", "omp", "FAKE_NO_STATE talk", "")])
        .await;
    let detail = setup
        .wait_for(id, "the step to wait with a Terminal", |detail| {
            row(detail, "talk")["terminal"].is_object()
        })
        .await;
    assert_eq!(row(&detail, "talk")["session"], Value::Null);

    let (status, body) = setup.reopen(id, "talk").await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains("session"), "{body}");
    assert_eq!(
        row(&setup.detail(id).await, "talk")["terminal"]["id"],
        terminal_id(&detail, "talk").as_str()
    );
}

#[tokio::test]
async fn reopen_answers_422_for_a_program_that_is_gone_or_a_directory_that_is_gone_and_keeps_the_exited_terminal()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step("talk", "omp", "Talk it over.", "")])
        .await;
    let first = setup.exit_source(id, "talk", "omp").await;

    // The directory goes first, then the program.
    let hidden = setup.repo.with_file_name("repo-away");
    std::fs::rename(&setup.repo, &hidden).unwrap();
    let (status, body) = setup.reopen(id, "talk").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("does not exist"), "{body}");
    std::fs::rename(&hidden, &setup.repo).unwrap();

    let program = setup.db_path.parent().unwrap().join("bin/omp-tui");
    std::fs::remove_file(&program).unwrap();
    let (status, body) = setup.reopen(id, "talk").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("not found"), "{body}");

    // Nothing changed: the step still waits, its exited Terminal is there.
    let detail = setup.detail(id).await;
    let talk = row(&detail, "talk");
    assert_eq!(talk["status"], "waiting");
    assert_eq!(talk["terminal"]["id"], first.as_str());
    assert_eq!(talk["terminal"]["state"], "exited");
    assert_eq!(detail["status"], "waiting");
}

#[tokio::test]
async fn reopen_answers_404_for_an_unknown_workflow_step_or_malformed_id() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step("talk", "claude-code", "Talk it over.", "")])
        .await;
    setup.waiting_with_terminal(id, "talk").await;

    for (workflow, step) in [("9999", "talk"), ("abc", "talk"), ("-1", "talk")] {
        let (status, body) = setup
            .send(
                "POST",
                &format!("/api/workflows/{workflow}/steps/{step}/reopen"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{workflow}: {body}");
    }
    let (status, body) = setup.reopen(id, "nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(
        setup
            .get("/api/terminals")
            .await
            .1
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn after_a_clear_the_step_follows_the_new_session_announces_it_and_step_done_reads_that_one()
{
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[tui_step("talk", source, "Talk it over.", "")])
            .await;
        let detail = setup.waiting_with_terminal(id, "talk").await;
        let terminal_id = terminal_id(&detail, "talk");
        let first = session_id(&detail, "talk");
        setup.replies(source, &first, 1).await;
        let mut events = setup.events().await;

        // What `/clear` does: the Source goes on in a new session.
        setup.type_line(&terminal_id, "session");

        let change = json!({ "workflow_id": id, "project_id": setup.project_id });
        assert_eq!(next_workflow_change(&mut events).await, change, "{source}");
        let detail = setup
            .wait_for(id, "the step to follow the new session", |detail| {
                session_id_of(detail, "talk").is_some_and(|session| session != first)
            })
            .await;
        let second = session_id(&detail, "talk");
        setup.replies(source, &second, 1).await;

        let (status, body) = setup.done(id, "talk").await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let detail = setup.finished(id).await;
        assert_eq!(
            deliverable(&detail, "talk"),
            format!("new session {second}"),
            "{source}"
        );
        // Only the new session is linked to the step.
        let (_, old) = setup.get(&format!("/api/sessions/{source}/{first}")).await;
        assert_eq!(old["workflow"], Value::Null, "{source}");
        let (_, new) = setup.get(&format!("/api/sessions/{source}/{second}")).await;
        assert_eq!(
            new["workflow"],
            json!({ "id": id, "name": detail["name"], "step_id": "talk", "item_id": null }),
            "{source}"
        );
    }
}

#[tokio::test]
async fn reopen_after_a_clear_resumes_the_new_session() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[tui_step(
                "talk",
                source,
                "Talk it over.",
                "permissions: edits",
            )])
            .await;
        let detail = setup.waiting_with_terminal(id, "talk").await;
        let first = session_id(&detail, "talk");
        setup.type_line(&terminal_id(&detail, "talk"), "session");
        let detail = setup
            .wait_for(id, "the step to follow the new session", |detail| {
                session_id_of(detail, "talk").is_some_and(|session| session != first)
            })
            .await;
        let second = session_id(&detail, "talk");
        setup.exit_source(id, "talk", source).await;

        let (status, body) = setup.reopen(id, "talk").await;

        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let reopened = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        setup.running_in(id, "talk", &reopened).await;
        setup.type_line(&reopened, "args");
        let replies = setup.replies(source, &second, 2).await;
        assert_eq!(
            replies.last().unwrap(),
            &resume_flags(source, &second),
            "{source}"
        );
        assert_eq!(session_id(&setup.detail(id).await, "talk"), second);
    }
}

/// The `session_id` of step `id`, `None` before it has one.
fn session_id_of(detail: &Value, id: &str) -> Option<String> {
    row(detail, id)["session"]["session_id"]
        .as_str()
        .map(str::to_string)
}

// --- Resuming a step's session from the Terminal routes (ticket #117): no
// second process writes a session a step is writing.

impl Setup {
    /// `POST /api/terminals` resuming a session, as the session page does.
    async fn resume_session(&self, source: &str, session: &str) -> (StatusCode, String) {
        self.send(
            "POST",
            "/api/terminals",
            Some(json!({ "resume": { "source": source, "session_id": session } })),
        )
        .await
    }

    /// Whether the Archive says the session was launched from the UI.
    async fn is_launched(&self, source: &str, session: &str) -> bool {
        let (status, archived) = self.get(&format!("/api/sessions/{source}/{session}")).await;
        assert_eq!(status, StatusCode::OK, "{archived}");
        archived["launched"] == true
    }

    /// Waits until the Archive holds the session: the Source wrote its
    /// file, and the index (the seam's ticker, or the watch) has read it.
    /// A step that failed was not indexed by the engine (it reads the
    /// Archive only for a deliverable), so a test that resumes its session
    /// right away waits for this first.
    async fn session_archived(&self, source: &str, session: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let (status, archived) = self.get(&format!("/api/sessions/{source}/{session}")).await;
            if status == StatusCode::OK {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {source}/{session} in the Archive: {status} {archived}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test]
async fn resuming_the_session_of_a_running_step_or_of_a_step_waiting_for_the_user_answers_409_naming_the_workflow()
 {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with("hang", source, "do it FAKE_HANG", ""),
                tui_step("talk", source, "Talk it over.", ""),
            ])
            .await;
        let detail = setup
            .wait_for(id, "both steps to have a session", |detail| {
                row(detail, "hang")["session"].is_object()
                    && row(detail, "talk")["session"].is_object()
                    && row(detail, "talk")["status"] == "waiting"
            })
            .await;
        let running = session_id(&detail, "hang");
        let talk = session_id(&detail, "talk");
        setup.replies(source, &talk, 1).await;
        let name = detail["name"].as_str().unwrap();

        for (step, session) in [("hang", &running), ("talk", &talk)] {
            let (status, body) = setup.resume_session(source, session).await;

            assert_eq!(status, StatusCode::CONFLICT, "{source}/{step}: {body}");
            assert!(
                body.contains(name) && body.contains(step),
                "{source}/{step}: {body}"
            );
        }
        // Nothing started: the one Terminal is the interactive step's.
        let (_, terminals) = setup.get("/api/terminals").await;
        assert_eq!(terminals.as_array().unwrap().len(), 1, "{source}");
        assert_eq!(
            row(&setup.detail(id).await, "hang")["status"],
            "running",
            "{source}"
        );

        // Once the user ended the interactive step, its session resumes.
        let (status, body) = setup.done(id, "talk").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let (status, body) = setup.resume_session(source, &talk).await;
        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        assert!(setup.is_launched(source, &talk).await, "{source}");

        // The hanging fake is killed with the Workflow.
        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
    }
}

#[tokio::test]
async fn the_session_of_a_gate_waiting_done_failed_or_stopped_step_resumes_as_a_launched_session() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with("fine", source, "do fine", ""),
                step_with("empty", source, "do it FAKE_NO_REPLY", ""),
                step_with("gated", source, "Write.", "gate: true"),
                step_with("late", source, "Write later.", "gate: true"),
            ])
            .await;
        let detail = setup
            .wait_for(id, "the steps to settle", |detail| {
                row(detail, "fine")["status"] == "done"
                    && row(detail, "empty")["status"] == "failed"
                    && row(detail, "gated")["status"] == "waiting"
                    && row(detail, "late")["status"] == "waiting"
            })
            .await;

        for step in ["fine", "empty", "gated"] {
            let session = session_id(&detail, step);
            assert!(
                !setup.is_launched(source, &session).await,
                "{source}/{step}"
            );

            let (status, body) = setup.resume_session(source, &session).await;

            assert_eq!(status, StatusCode::CREATED, "{source}/{step}: {body}");
            assert!(setup.is_launched(source, &session).await, "{source}/{step}");
        }

        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        setup.stopped(id).await;
        let late = session_id(&detail, "late");
        let (status, body) = setup.resume_session(source, &late).await;
        assert_eq!(status, StatusCode::CREATED, "{source}/late: {body}");
        assert!(setup.is_launched(source, &late).await, "{source}/late");
    }
}

// --- Stop and `serve` shutdown close the Terminals of the steps (ticket #118).

#[tokio::test]
async fn stop_closes_the_terminal_of_a_waiting_interactive_step_and_kills_a_parallel_autonomous_one()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                tui_step("talk", source, "Talk it over.", ""),
                step_with("hang", "omp", "do it FAKE_HANG", ""),
                step_with("last", "omp", "Finish.", "needs: [talk]"),
            ])
            .await;
        setup.waiting_with_terminal(id, "talk").await;
        // The interactive fake and the autonomous one.
        let pids = setup.hanging(2).await;
        assert!(pids.iter().all(|pid| is_alive(*pid)), "{source}");
        let mut events = setup.events().await;

        let (status, body) = setup.stop(id).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        // Both processes are gone when the answer comes.
        assert!(pids.iter().all(|pid| !is_alive(*pid)), "{source}: {pids:?}");
        assert_eq!(setup.get("/api/terminals").await.1, json!([]), "{source}");
        let detail = setup.detail(id).await;
        assert_eq!(detail["status"], "stopped", "{source}: {detail:#}");
        assert_eq!(detail["stop_reason"], "user", "{source}");
        for stopped in ["talk", "hang"] {
            let step = row(&detail, stopped);
            assert_eq!(step["status"], "stopped", "{source}/{stopped}");
            assert!(at(&step["ended_at"]) >= at(&step["started_at"]));
        }
        assert_eq!(row(&detail, "talk")["terminal"], Value::Null, "{source}");
        assert_eq!(row(&detail, "last")["status"], "pending", "{source}");
        assert_eq!(
            next_workflow_change(&mut events).await,
            json!({ "workflow_id": id, "project_id": setup.project_id }),
            "{source}"
        );
        // Nothing starts or changes afterwards.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(setup.detail(id).await, detail, "{source}");
    }
}

#[tokio::test]
async fn stop_kills_a_step_terminal_that_ignores_sighup_after_the_grace_and_answers_only_then() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step("talk", "claude-code", "FAKE_IGNORE_HUP Talk.", "")])
        .await;
    setup.waiting_with_terminal(id, "talk").await;
    let pids = setup.hanging(1).await;
    let started = Instant::now();

    let (status, body) = setup.stop(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // `SIGHUP` did nothing: the Terminal's grace (3 s) ran out, then
    // `SIGKILL`, before the answer.
    assert!(
        started.elapsed() >= Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    // Killed, but its Terminal's waiter may reap it a moment after the
    // answer (as for a Terminal's own Close).
    let deadline = Instant::now() + Duration::from_secs(1);
    while is_alive(pids[0]) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!is_alive(pids[0]), "{pids:?}");
    assert_eq!(setup.terminal_count().await, 0);
    let detail = setup.detail(id).await;
    assert_eq!(row(&detail, "talk")["status"], "stopped", "{detail:#}");
}

#[tokio::test]
async fn stopping_a_step_whose_terminal_already_exited_or_was_closed_still_stops_it() {
    let setup = Setup::faked().await;
    let exited = setup.run(&[tui_step("talk", "omp", "Talk.", "")]).await;
    let closed = setup.run(&[tui_step("talk", "omp", "Talk.", "")]).await;
    let exited_detail = setup.waiting_with_terminal(exited, "talk").await;
    let closed_detail = setup.waiting_with_terminal(closed, "talk").await;
    setup.type_line(&terminal_id(&exited_detail, "talk"), "exit 3");
    setup
        .close_terminal(&terminal_id(&closed_detail, "talk"))
        .await;
    setup
        .wait_for(exited, "the Source to exit", |detail| {
            row(detail, "talk")["terminal"]["state"] == "exited"
        })
        .await;

    for id in [exited, closed] {
        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        let detail = setup.detail(id).await;
        assert_eq!(detail["status"], "stopped", "{detail:#}");
        assert_eq!(row(&detail, "talk")["status"], "stopped");
        assert_eq!(row(&detail, "talk")["terminal"], Value::Null);
    }
}

#[tokio::test]
async fn the_engines_shutdown_alone_closes_every_step_terminal_and_stops_every_workflow() {
    let setup = Setup::faked().await;
    let first = setup
        .run(&[
            tui_step("talk", "omp", "Talk.", ""),
            step_with("hang", "omp", "do it FAKE_HANG", ""),
        ])
        .await;
    let second = setup
        .run(&[tui_step("talk", "claude-code", "Talk.", "")])
        .await;
    setup.waiting_with_terminal(first, "talk").await;
    setup.waiting_with_terminal(second, "talk").await;
    let pids = setup.hanging(3).await;
    let mut events = setup.events().await;

    // The Terminals' own shutdown is not called: the engine closes them.
    setup.workflows.shutdown().await;

    assert!(pids.iter().all(|pid| !is_alive(*pid)), "{pids:?}");
    assert_eq!(setup.get("/api/terminals").await.1, json!([]));
    for id in [first, second] {
        let detail = setup.detail(id).await;
        assert_eq!(detail["status"], "stopped", "{detail:#}");
        assert_eq!(detail["stop_reason"], "serve");
        let talk = row(&detail, "talk");
        assert_eq!(talk["status"], "stopped");
        assert_eq!(talk["terminal"], Value::Null);
        assert!(at(&talk["ended_at"]) >= at(&talk["started_at"]));
    }
    assert_eq!(row(&setup.detail(first).await, "hang")["status"], "stopped");
    let mut announced = Vec::new();
    for _ in 0..2 {
        announced.push(next_workflow_change(&mut events).await["workflow_id"].clone());
    }
    announced.sort_by_key(|id| id.as_i64());
    assert_eq!(announced, vec![json!(first), json!(second)]);
}

#[tokio::test]
async fn serves_shutdown_leaves_no_step_terminal_process_alive() {
    let mut setup = Setup::faked().await;
    let id = setup
        .run(&[
            tui_step("talk", "claude-code", "Talk.", ""),
            step_with("hang", "omp", "do it FAKE_HANG", ""),
        ])
        .await;
    setup.waiting_with_terminal(id, "talk").await;
    let pids = setup.hanging(2).await;

    setup.shutdown.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(10), &mut setup.serving)
        .await
        .expect("serve returns within 10 seconds")
        .unwrap()
        .unwrap();

    assert!(pids.iter().all(|pid| !is_alive(*pid)), "{pids:?}");
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "stopped", "{detail:#}");
    assert_eq!(detail["stop_reason"], "serve");
    assert_eq!(row(&detail, "talk")["status"], "stopped");
    assert_eq!(row(&detail, "hang")["status"], "stopped");
}

// --- Takeover of a failed or gate-waiting autonomous step (ticket #119).

impl Setup {
    /// `POST /api/workflows/{id}/steps/{step}/takeover`.
    async fn takeover(&self, id: i64, step: &str) -> (StatusCode, String) {
        self.send(
            "POST",
            &format!("/api/workflows/{id}/steps/{step}/takeover"),
            None,
        )
        .await
    }

    /// How many Terminals are open.
    async fn terminal_count(&self) -> usize {
        self.get("/api/terminals").await.1.as_array().unwrap().len()
    }
}

#[tokio::test]
async fn takeover_of_a_failed_step_revives_the_workflow_resumes_its_session_without_a_prompt_and_step_done_ends_it()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        // `draft` writes its session then exits non-zero; its Workflow is
        // over (`last` can never start), so the engine no longer holds it.
        let id = setup
            .run(&[
                step_with(
                    "draft",
                    source,
                    "FAKE_EXIT_LATE Write.",
                    "permissions: edits",
                ),
                step_with("last", "omp", "Finish.", "needs: [draft]"),
            ])
            .await;
        let failed = setup.finished(id).await;
        assert_eq!(failed["status"], "failed", "{source}: {failed:#}");
        assert!(failed["ended_at"].is_string(), "{source}");
        let draft = row(&failed, "draft");
        assert_eq!(draft["failure"], "exit code 3", "{source}");
        assert_eq!(draft["can_take_over"], true, "{source}");
        let session = session_id(&failed, "draft");
        let mut events = setup.events().await;

        let (status, body) = setup.takeover(id, "draft").await;

        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        let detail = setup.running_in(id, "draft", &terminal).await;
        // One write: the Workflow is waiting again, the step waits for the
        // user and was taken over, its failure reason is kept.
        assert_eq!(detail["status"], "waiting", "{source}: {detail:#}");
        assert_eq!(detail["ended_at"], Value::Null, "{source}");
        let draft = row(&detail, "draft");
        assert_eq!(draft["status"], "waiting", "{source}");
        assert_eq!(draft["waiting_for"], "user", "{source}");
        assert_eq!(draft["can_take_over"], false, "{source}");
        assert_eq!(draft["failure"], "exit code 3", "{source}");
        assert_eq!(draft["ended_at"], Value::Null, "{source}");
        assert!(draft["taken_over_at"].is_string(), "{source}");
        assert_eq!(session_id(&detail, "draft"), session, "{source}");
        assert_eq!(row(&detail, "last")["status"], "pending", "{source}");
        assert_eq!(
            next_workflow_change(&mut events).await,
            json!({ "workflow_id": id, "project_id": setup.project_id }),
            "{source}"
        );

        // The same session resumed (never a fork), with the step's flags and
        // no prompt (the fake refuses a resume that has one).
        setup.type_line(&terminal, "args");
        let replies = setup.replies(source, &session, 2).await;
        assert_eq!(
            replies.last().unwrap(),
            &step_resume_flags(source, &session, "draft"),
            "{source}"
        );
        // Taken over once: no second Takeover.
        let (status, _) = setup.takeover(id, "draft").await;
        assert_eq!(status, StatusCode::CONFLICT, "{source}");

        // The user finishes the draft by hand: Step done ends the step and
        // starts its dependant.
        setup.type_line(&terminal, "reply_marked the finished draft");
        setup.session_file_holds("the finished draft").await;
        let (status, body) = setup.done(id, "draft").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");

        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        let draft = row(&detail, "draft");
        assert_eq!(draft["status"], "done", "{source}");
        assert_eq!(draft["deliverable"], "the finished draft", "{source}");
        assert!(draft["taken_over_at"].is_string(), "{source}");
        assert!(at(&draft["ended_at"]) >= at(&draft["started_at"]));
        assert!(
            deliverable(&detail, "last").contains("### draft\n\nthe finished draft"),
            "{source}"
        );
        let detail = setup
            .wait_for(id, "the Terminal to be closed", |detail| {
                row(detail, "draft")["terminal"].is_null()
            })
            .await;
        assert!(detail["ended_at"].is_string(), "{source}");
        assert_eq!(setup.terminal_count().await, 0, "{source}");
    }
}

#[tokio::test]
async fn an_autonomous_step_without_a_marked_reply_fails_with_no_deliverable_and_retry_and_takeover_apply()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with("draft", source, "FAKE_UNMARKED Write.", ""),
                step_with("last", "omp", "Finish.", "needs: [draft]"),
            ])
            .await;
        let failed = setup.finished(id).await;
        assert_eq!(failed["status"], "failed", "{source}: {failed:#}");
        let draft = row(&failed, "draft");
        assert_eq!(draft["failure"], NO_MARKED_REPLY, "{source}");
        assert_eq!(draft["deliverable"], Value::Null, "{source}");
        assert_eq!(draft["can_retry"], true, "{source}");
        assert_eq!(draft["can_take_over"], true, "{source}");
        assert_eq!(row(&failed, "last")["status"], "pending", "{source}");

        // Retry runs it again in a new session (it fails the same way: the
        // marker is in its prompt).
        let (status, body) = setup.retry(id, "draft").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let again = setup.finished(id).await;
        let draft = row(&again, "draft");
        assert_eq!(draft["failure"], NO_MARKED_REPLY, "{source}: {again:#}");
        assert_eq!(
            draft["earlier_sessions"].as_array().unwrap().len(),
            1,
            "{source}"
        );

        // Takeover resumes the session; with no Marked reply anywhere,
        // Step done answers 409 and the step stays waiting.
        let (status, body) = setup.takeover(id, "draft").await;
        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        setup.running_in(id, "draft", &terminal).await;
        let (status, body) = setup.done(id, "draft").await;
        assert_eq!(status, StatusCode::CONFLICT, "{source}: {body}");
        assert!(body.contains(ASK_FOR_DELIVERABLE), "{source}: {body}");
        assert_eq!(
            row(&setup.detail(id).await, "draft")["status"],
            "waiting",
            "{source}"
        );

        // The user asks the agent for its deliverable: it is accepted.
        setup.type_line(&terminal, "reply_marked the finished draft");
        setup.session_file_holds("the finished draft").await;
        let (status, body) = setup.done(id, "draft").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let detail = setup.finished(id).await;
        assert_eq!(
            row(&detail, "draft")["deliverable"],
            "the finished draft",
            "{source}"
        );
    }
}

#[tokio::test]
async fn takeover_of_a_gate_waiting_step_refuses_approve_and_step_done_approves_it_even_without_a_new_marked_reply()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with("draft", source, "Write.", "gate: true"),
                step_with("last", "omp", "Finish.", "needs: [draft]"),
            ])
            .await;
        let waiting = setup.waiting(id, "draft").await;
        assert_eq!(row(&waiting, "draft")["waiting_for"], "gate", "{source}");
        assert_eq!(row(&waiting, "draft")["can_take_over"], true, "{source}");
        let original = deliverable(&waiting, "draft");

        let (status, body) = setup.takeover(id, "draft").await;

        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        let detail = setup.running_in(id, "draft", &terminal).await;
        let draft = row(&detail, "draft");
        assert_eq!(draft["status"], "waiting", "{source}");
        assert_eq!(draft["waiting_for"], "user", "{source}");
        assert!(draft["taken_over_at"].is_string(), "{source}");
        // The gate is gone: the step is the user's now.
        let (status, body) = setup.approve(id, "draft").await;
        assert_eq!(status, StatusCode::CONFLICT, "{source}: {body}");
        let (status, body) = setup.refuse(id, "draft", "again").await;
        assert_eq!(status, StatusCode::CONFLICT, "{source}: {body}");
        assert_eq!(row(&setup.detail(id).await, "last")["status"], "pending");

        // Step done with no new Marked reply: the last one, written before
        // the Takeover, is the deliverable, and it is also the approval (no
        // second one is needed).
        let (status, body) = setup.done(id, "draft").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        let draft = row(&detail, "draft");
        assert_eq!(draft["status"], "done", "{source}");
        assert_eq!(draft["deliverable"], original.as_str(), "{source}");
        assert!(draft["taken_over_at"].is_string(), "{source}");
        assert_eq!(row(&detail, "last")["status"], "done", "{source}");
    }
}

#[tokio::test]
async fn takeover_of_a_failed_step_of_a_workflow_the_engine_still_holds_ignores_a_skill_gone_since_launch()
 {
    let setup = Setup::faked().await;
    // `hang` keeps the Workflow in progress, so the engine holds it.
    let id = setup
        .run(&[
            step_with("draft", "omp", "FAKE_EXIT_LATE Write.", "skills: [tdd]"),
            step_with("hang", "omp", "do it FAKE_HANG", ""),
        ])
        .await;
    let detail = setup
        .wait_for(id, "draft to fail and hang to run", |detail| {
            row(detail, "draft")["status"] == "failed" && row(detail, "hang")["status"] == "running"
        })
        .await;
    assert_eq!(detail["ended_at"], Value::Null);
    std::fs::remove_dir_all(setup.repo.join(".agents/skills/tdd")).unwrap();

    let (status, body) = setup.takeover(id, "draft").await;

    assert_eq!(status, StatusCode::CREATED, "{body}");
    let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    let detail = setup.running_in(id, "draft", &terminal).await;
    assert_eq!(detail["status"], "waiting", "{detail:#}");
    assert_eq!(row(&detail, "hang")["status"], "running");

    // Stop closes the taken-over step's Terminal and kills the other step.
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.stopped(id).await;
    assert_eq!(row(&detail, "draft")["status"], "stopped");
    assert_eq!(row(&detail, "draft")["terminal"], Value::Null);
    assert_eq!(setup.terminal_count().await, 0);
}

#[tokio::test]
async fn takeover_of_a_workflow_the_engine_no_longer_holds_resolves_the_skills_of_its_pending_steps_only()
 {
    let setup = Setup::faked().await;
    setup.write_skill("grilling");
    setup.write_skill("review");
    // `spec` is done, `draft` fails with its session, `last` is pending.
    let id = setup
        .run(&[
            step_with("spec", "omp", "Write.", "skills: [grilling]"),
            step_with(
                "draft",
                "omp",
                "FAKE_EXIT_LATE Write.",
                "needs: [spec]\nskills: [tdd]",
            ),
            step_with("last", "omp", "Finish.", "needs: [draft]\nskills: [review]"),
        ])
        .await;
    let failed = setup.finished(id).await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    let skills = setup.repo.join(".agents/skills");

    // A skill of the pending step is gone: `last` could not start.
    std::fs::remove_dir_all(skills.join("review")).unwrap();
    let (status, body) = setup.takeover(id, "draft").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("review"), "{body}");
    assert_eq!(setup.detail(id).await, failed);
    assert_eq!(setup.terminal_count().await, 0);

    // The skills of the done step and of the step taken over (resumed with
    // no prompt) are never needed again: their absence blocks nothing.
    setup.write_skill("review");
    std::fs::remove_dir_all(skills.join("grilling")).unwrap();
    std::fs::remove_dir_all(skills.join("tdd")).unwrap();
    let (status, body) = setup.takeover(id, "draft").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    setup.running_in(id, "draft", &terminal).await;

    // The pending step starts with the skill resolved at the Takeover.
    setup.type_line(&terminal, "reply_marked the finished draft");
    setup.session_file_holds("the finished draft").await;
    let (status, body) = setup.done(id, "draft").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    let last = deliverable(&detail, "last");
    assert!(last.contains("`.agents/skills/review/SKILL.md`"), "{last}");
}

#[tokio::test]
async fn takeover_answers_409_when_the_step_cannot_be_taken_over_and_changes_nothing() {
    let setup = Setup::faked().await;
    let no_session = setup
        .run(&[step_with("only", "omp", "FAKE_EXIT_3 do it", "")])
        .await;
    let not_archived = setup
        .run(&[step_with("only", "omp", "FAKE_NO_FILE do it", "")])
        .await;
    let done = setup.run(&[step_with("only", "omp", "do it", "")]).await;
    let pending = setup
        .run(&[
            step_with("first", "omp", "FAKE_EXIT_3 do it", ""),
            step_with("second", "omp", "do it", "needs: [first]"),
        ])
        .await;
    let interactive = setup.run(&[tui_step("talk", "omp", "Talk.", "")]).await;
    let running_and_failed = setup
        .run(&[
            step_with("hang", "omp", "do it FAKE_HANG", ""),
            step_with("late", "omp", "FAKE_EXIT_LATE do it", ""),
        ])
        .await;
    let in_terminal = setup
        .run(&[step_with("only", "omp", "FAKE_EXIT_LATE do it", "")])
        .await;
    for id in [no_session, not_archived, done, pending, in_terminal] {
        setup.finished(id).await;
    }
    setup.waiting_with_terminal(interactive, "talk").await;
    setup
        .wait_for(
            running_and_failed,
            "hang to run and late to fail",
            |detail| {
                row(detail, "hang")["status"] == "running"
                    && row(detail, "late")["status"] == "failed"
            },
        )
        .await;
    // A Terminal of the user runs the session of `in_terminal`'s step.
    let session = session_id(&setup.detail(in_terminal).await, "only");
    let (status, body) = setup.resume_session("omp", &session).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // A stopped Workflow: its failed step is not taken over any more.
    let stopped = setup
        .run(&[
            step_with("hang", "omp", "do it FAKE_HANG", ""),
            step_with("late", "omp", "FAKE_EXIT_LATE do it", ""),
        ])
        .await;
    setup
        .wait_for(stopped, "hang to run and late to fail", |detail| {
            row(detail, "hang")["status"] == "running" && row(detail, "late")["status"] == "failed"
        })
        .await;
    let (status, body) = setup.stop(stopped).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let cases = [
        (no_session, "only", "no session"),
        (not_archived, "only", "Archive"),
        (done, "only", "done"),
        (pending, "second", "pending"),
        (interactive, "talk", "interactive"),
        (running_and_failed, "hang", "running"),
        (in_terminal, "only", "Terminal"),
        (stopped, "late", "stopped"),
    ];
    let terminals_before = setup.terminal_count().await;
    for (id, step, reason) in cases {
        let before = setup.detail(id).await;

        let (status, body) = setup.takeover(id, step).await;

        assert_eq!(status, StatusCode::CONFLICT, "{step} of {id}: {body}");
        assert!(body.contains(reason), "{step} of {id}: {body}");
        assert_eq!(setup.detail(id).await, before, "{step} of {id}");
        assert_eq!(setup.terminal_count().await, terminals_before, "{step}");
    }
}

#[tokio::test]
async fn takeover_answers_422_for_a_directory_or_a_program_that_is_gone_and_changes_nothing() {
    let setup = Setup::faked().await;
    let directory = setup
        .run(&[step_with("only", "omp", "FAKE_EXIT_LATE do it", "")])
        .await;
    let program = setup
        .run(&[step_with("only", "omp", "FAKE_EXIT_LATE do it", "")])
        .await;
    let before = (
        setup.finished(directory).await,
        setup.finished(program).await,
    );

    // The directory goes first.
    let hidden = setup.repo.with_file_name("repo-away");
    std::fs::rename(&setup.repo, &hidden).unwrap();
    let (status, body) = setup.takeover(directory, "only").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("does not exist"), "{body}");
    std::fs::rename(&hidden, &setup.repo).unwrap();
    assert_eq!(setup.detail(directory).await, before.0);

    let tui = setup.db_path.parent().unwrap().join("bin/omp-tui");
    std::fs::remove_file(&tui).unwrap();
    let (status, body) = setup.takeover(program, "only").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("not found"), "{body}");
    assert_eq!(setup.detail(program).await, before.1);
    assert_eq!(setup.terminal_count().await, 0);
}

#[tokio::test]
async fn takeover_answers_404_for_an_unknown_workflow_step_or_malformed_id() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("only", "omp", "FAKE_EXIT_LATE do it", "")])
        .await;
    setup.finished(id).await;

    for (workflow, step) in [("9999", "only"), ("abc", "only"), ("-1", "only")] {
        let (status, body) = setup
            .send(
                "POST",
                &format!("/api/workflows/{workflow}/steps/{step}/takeover"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{workflow}: {body}");
    }
    let (status, body) = setup.takeover(id, "nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(setup.terminal_count().await, 0);
}

// --- Repeated steps (ticket #128, spec #123): one session per item.

/// A deliverable holding an items block: `(id, needs, prompt)` per item.
fn items_block(items: &[(&str, &[&str], &str)]) -> String {
    let mut text = String::from("The items:\n\n```items\n");
    for (id, needs, prompt) in items {
        text.push_str(&format!("- id: {id}\n"));
        if !needs.is_empty() {
            text.push_str(&format!("  needs: [{}]\n", needs.join(", ")));
        }
        text.push_str(&format!("  prompt: {prompt}\n"));
    }
    text.push_str("```\n");
    text
}

/// Like [`item_row`], but `null` while the step's items are not frozen or
/// the step has no such item: for the conditions the tests wait on.
fn maybe_item<'a>(detail: &'a Value, step: &str, item: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    row(detail, step)["items"]
        .as_array()
        .and_then(|items| items.iter().find(|row| row["id"] == item))
        .unwrap_or(&NULL)
}

/// The id of the Terminal item `item` of step `step` has open.
fn item_terminal_id(detail: &Value, step: &str, item: &str) -> String {
    item_row(detail, step, item)["terminal"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("item {item} has no terminal: {detail:#}"))
        .to_string()
}

/// The id of the session item `item` of step `step` follows.
fn item_session_id(detail: &Value, step: &str, item: &str) -> String {
    item_row(detail, step, item)["session"]["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("item {item} has no session: {detail:#}"))
        .to_string()
}

/// The row of item `item` of step `step`.
fn item_row<'a>(detail: &'a Value, step: &str, item: &str) -> &'a Value {
    row(detail, step)["items"]
        .as_array()
        .unwrap_or_else(|| panic!("step {step} has no items: {detail:#}"))
        .iter()
        .find(|row| row["id"] == item)
        .unwrap_or_else(|| panic!("no item {item} in {detail:#}"))
}

/// The ids of the items of step `step`, in the order the row lists them.
fn item_ids(detail: &Value, step: &str) -> Vec<String> {
    row(detail, step)["items"]
        .as_array()
        .unwrap_or_else(|| panic!("step {step} has no items: {detail:#}"))
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_string())
        .collect()
}

/// The statuses of the items of step `step`, in the order the row lists them.
fn item_statuses(detail: &Value, step: &str) -> Vec<String> {
    row(detail, step)["items"]
        .as_array()
        .unwrap_or_else(|| panic!("step {step} has no items: {detail:#}"))
        .iter()
        .map(|item| item["status"].as_str().unwrap().to_string())
        .collect()
}

impl Setup {
    /// Writes `text` where the fakes read the Reply a test chooses and
    /// returns the marker that makes a step reply with it.
    fn reply_marker(&self, name: &str, text: &str) -> String {
        let dir = self.repo.parent().unwrap().join("replies");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        format!("FAKE_REPLY_FILE={}", path.display())
    }

    /// Runs `tickets` (oh-my-pi, replying with `reply`, `upstream_extra`
    /// lines after its prompt), then `implement` once per item of its
    /// deliverable (oh-my-pi), then `review` (Claude Code), which needs
    /// `implement`.
    async fn run_items(&self, reply: &str, upstream_extra: &str) -> i64 {
        self.run_items_with(reply, upstream_extra, "").await
    }

    /// Like [`Setup::run_items`], with `repeated_extra` lines after the
    /// prompt of `implement` (`gate: true`, say).
    async fn run_items_with(&self, reply: &str, upstream_extra: &str, repeated_extra: &str) -> i64 {
        let marker = self.reply_marker("items", reply);
        self.run(&[
            step_with(
                "tickets",
                "omp",
                &format!("do tickets {marker}"),
                upstream_extra,
            ),
            step_with(
                "implement",
                "omp",
                "do implement",
                &format!("for_each: tickets\n{repeated_extra}"),
            ),
            step_with("review", "claude-code", "do review", "needs: [implement]"),
        ])
        .await
    }

    /// The path of the file of the oh-my-pi session `session_id`.
    fn omp_session_file(&self, session_id: &str) -> PathBuf {
        self.repo
            .parent()
            .unwrap()
            .join("home/.omp/agent/sessions/-fake-project")
            .join(format!("2026-09-20T10-00-00-000Z_{session_id}.jsonl"))
    }
}

#[tokio::test]
async fn a_repeated_step_runs_one_session_per_item_in_the_order_their_needs_allow_and_hands_every_deliverable_on()
 {
    let setup = Setup::faked().await;
    // t1 needs t2, so the run order is t2, t1, t3 (line order breaks ties).
    let block = items_block(&[
        ("t1", &["t2"], "do t1"),
        ("t2", &[], "do t2 FAKE_SLEEP"),
        ("t3", &[], "do t3"),
    ]);
    let id = setup.run_items(&block, "").await;

    // While t2 runs: the step is running on it, the others wait, the
    // Workflow runs, what needs the step has not started.
    let running = setup
        .wait_for(id, "t2 to run", |detail| {
            maybe_item(detail, "implement", "t2")["status"] == "running"
        })
        .await;
    assert_eq!(running["status"], "running");
    let step = row(&running, "implement");
    assert_eq!(step["status"], "running");
    assert_eq!(step["waiting_for"], Value::Null);
    assert_eq!(step["failure"], Value::Null);
    assert_eq!(item_ids(&running, "implement"), ["t2", "t1", "t3"]);
    assert_eq!(
        item_statuses(&running, "implement"),
        ["running", "pending", "pending"]
    );
    assert_eq!(step["items"][1]["needs"], json!(["t2"]));
    assert_eq!(step["items"][1]["prompt"], "do t1");
    assert_eq!(step["session"], Value::Null);
    // A step that is not parallel gives its items no worktree or branch.
    for item in &step["items"].as_array().unwrap().clone() {
        assert!(item.get("worktree").is_some_and(Value::is_null), "{item:#}");
        assert!(item.get("branch").is_some_and(Value::is_null), "{item:#}");
    }
    assert_eq!(row(&running, "review")["status"], "pending");

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert!(detail["ended_at"].is_string());
    let tickets = deliverable(&detail, "tickets");
    assert_eq!(tickets, block.trim_end());
    let implement = row(&detail, "implement");
    assert_eq!(implement["status"], "done");
    assert_eq!(implement["terminal"], Value::Null);
    assert_eq!(implement["session"], Value::Null);
    assert_eq!(implement["earlier_sessions"], json!([]));
    assert_eq!(item_ids(&detail, "implement"), ["t2", "t1", "t3"]);
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "done", "done"]
    );
    let repo = setup.repo.to_str().unwrap();
    let mut sessions = Vec::new();
    let mut previous_end = None;
    for (item, prompt) in [("t2", "do t2 FAKE_SLEEP"), ("t1", "do t1"), ("t3", "do t3")] {
        let row = item_row(&detail, "implement", item);
        // Items run one at a time, in that order.
        if let Some(end) = previous_end {
            assert!(at(&row["started_at"]) >= end, "{item}: {detail:#}");
        }
        previous_end = Some(at(&row["ended_at"]));
        sessions.push(row["session"]["session_id"].as_str().unwrap().to_string());
        assert_eq!(row["session"]["source"], "omp");
        assert_eq!(row["earlier_sessions"], json!([]));
        assert_eq!(row["failure"], Value::Null);

        // Exactly like a step: its Source's flags, the Workflow's
        // directory, the step's prompt, the upstream deliverable, and last
        // the item's own section, no other item's.
        let text = row["deliverable"].as_str().unwrap();
        assert!(!has_tag_line(text), "{text}");
        assert!(
            text.starts_with("args: -p --mode json --model m-implement --thinking low\n"),
            "{text}"
        );
        assert!(text.contains(&format!("\ncwd:{repo}\n")), "{text}");
        assert!(text.contains("\n\ndo implement\n"), "{text}");
        assert!(
            text.contains(&format!("### tickets\n\n{tickets}\n\n## Item {item}")),
            "{text}"
        );
        assert!(
            text.ends_with(&format!("\n\n## Item {item}\n\n{prompt}\nend")),
            "{text}"
        );
        assert_eq!(text.matches("## Item ").count(), 1, "{text}");
    }
    sessions.sort();
    sessions.dedup();
    assert_eq!(sessions.len(), 3, "one session per item");

    // The step's deliverable holds every item's, in run order, and is what
    // the step after it receives.
    let expected = ["t2", "t1", "t3"]
        .iter()
        .map(|item| {
            let text = item_row(&detail, "implement", item)["deliverable"]
                .as_str()
                .unwrap();
            format!("#### {item}\n\n{text}")
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    assert_eq!(deliverable(&detail, "implement"), expected);
    let review = deliverable(&detail, "review");
    assert!(
        review.contains(&format!("### implement\n\n{expected}")),
        "{review}"
    );
    assert_eq!(row(&detail, "review")["status"], "done");
}

#[tokio::test]
async fn an_upstream_step_whose_items_block_is_missing_or_invalid_fails_with_every_error_before_its_gate()
 {
    let cases: [(&str, &str, &[&str]); 4] = [
        ("no block", "Just prose.", &["items"]),
        (
            "two errors",
            "```items\n- id: t1\n- id: t2\n```\n",
            &["line 1:", "line 2:", "prompt"],
        ),
        (
            "unknown need",
            "```items\n- id: t1\n  needs: [ghost]\n  prompt: ok\n```\n",
            &["line 2:", "ghost"],
        ),
        ("empty", "```items\n```\n", &["empty"]),
    ];
    for (case, reply, expected) in cases {
        let setup = Setup::faked().await;
        // The gate would ask for approval of a list that cannot run.
        let id = setup.run_items(reply, "gate: true").await;

        let detail = setup.finished(id).await;

        assert_eq!(detail["status"], "failed", "{case}: {detail:#}");
        let tickets = row(&detail, "tickets");
        assert_eq!(tickets["status"], "failed", "{case}");
        assert_eq!(tickets["waiting_for"], Value::Null, "{case}");
        let failure = tickets["failure"].as_str().unwrap();
        assert!(
            failure.starts_with("invalid items block: "),
            "{case}: {failure}"
        );
        for part in expected {
            assert!(failure.contains(part), "{case}: {part:?} is in {failure:?}");
        }
        // Its deliverable is kept, so the user sees the block the errors
        // are about, but not handed on: nothing after the step started.
        assert_eq!(
            tickets["deliverable"].as_str().map(str::trim_end),
            Some(reply.trim_end()),
            "{case}"
        );
        let implement = row(&detail, "implement");
        assert_eq!(implement["status"], "pending", "{case}");
        assert_eq!(implement["items"], Value::Null, "{case}");
        assert_eq!(row(&detail, "review")["status"], "pending", "{case}");
    }
}

#[tokio::test]
async fn a_failed_item_does_not_stop_the_independent_items_and_leaves_its_dependants_pending() {
    let setup = Setup::faked().await;
    // Run order: t1, t2, t3, t4. t3 needs t2, which fails; t4 is independent.
    let block = items_block(&[
        ("t1", &[], "do t1"),
        ("t2", &[], "do t2 FAKE_EXIT_3"),
        ("t3", &["t2"], "do t3"),
        ("t4", &[], "do t4"),
    ]);
    let id = setup.run_items(&block, "").await;

    let detail = setup.finished(id).await;

    // Nothing else can start: the step, then the Workflow, are failed.
    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert!(detail["ended_at"].is_string());
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "failed", "pending", "done"]
    );
    let failed = item_row(&detail, "implement", "t2");
    assert_eq!(failed["failure"], "exit code 3");
    assert_eq!(failed["can_retry"], true);
    assert!(at(&failed["ended_at"]) >= at(&failed["started_at"]));
    // The independent item ran after the failure, one at a time.
    let independent = item_row(&detail, "implement", "t4");
    assert!(at(&independent["started_at"]) >= at(&failed["ended_at"]));
    assert!(independent["deliverable"].is_string());
    let dependant = item_row(&detail, "implement", "t3");
    for key in [
        "session",
        "deliverable",
        "failure",
        "started_at",
        "ended_at",
    ] {
        assert_eq!(dependant[key], Value::Null, "{key}");
    }

    // What the actions need lives on the items: the repeated step's own row
    // has no current item and carries none of it.
    let implement = row(&detail, "implement");
    assert_eq!(implement["status"], "failed");
    assert!(implement.get("current_item").is_none(), "{implement:#}");
    for key in [
        "waiting_for",
        "session",
        "failure",
        "taken_over_at",
        "terminal",
        "deliverable",
    ] {
        assert_eq!(implement[key], Value::Null, "{key}");
    }
    assert_eq!(implement["can_take_over"], false);
    assert_eq!(implement["can_retry"], false);
    assert_eq!(implement["earlier_sessions"], json!([]));
    assert_eq!(row(&detail, "review")["status"], "pending");
    assert_eq!(setup.workflows().await[0]["status"], "failed");
}

#[tokio::test]
async fn retry_and_takeover_of_a_failed_item_answer_409_while_another_item_of_a_one_at_a_time_step_is_active()
 {
    let setup = Setup::faked().await;
    let (fail, fixed) = setup.fail_until("t1");
    let release = setup.release_path("t2");
    let wait = format!("FAKE_WAIT_UNTIL={}", release.display());
    let block = items_block(&[
        ("t1", &[], &format!("do t1 {fail}")),
        ("t2", &[], &format!("do t2 {wait}")),
    ]);
    let id = setup.run_items(&block, "").await;
    let running = setup
        .wait_for(id, "t2 to run once t1 failed", |detail| {
            maybe_item(detail, "implement", "t2")["status"] == "running"
        })
        .await;

    // t2 runs in the Workflow's directory: a second session of t1 there
    // would share it, so neither its row nor its routes allow one.
    let failed = item_row(&running, "implement", "t1");
    assert_eq!(failed["status"], "failed", "{failed:#}");
    assert_eq!(failed["can_retry"], false, "{failed:#}");
    assert_eq!(failed["can_take_over"], false, "{failed:#}");
    for (status, body) in [
        setup.retry_item(id, "implement", "t1").await,
        setup.takeover_item(id, "implement", "t1").await,
    ] {
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(
            body,
            "item \"t2\" of step \"implement\" is active: the step runs its items one at a time"
        );
    }
    assert_eq!(item_row(&setup.detail(id).await, "implement", "t1"), failed);

    // Once nothing else is active, t1 can be retried.
    std::fs::write(&release, "").unwrap();
    let detail = setup.finished(id).await;
    assert_eq!(item_statuses(&detail, "implement"), ["failed", "done"]);
    let failed = item_row(&detail, "implement", "t1");
    assert_eq!(failed["can_retry"], true, "{failed:#}");
    assert_eq!(failed["can_take_over"], true, "{failed:#}");
    std::fs::write(&fixed, "").unwrap();
    let (status, body) = setup.retry_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
}

#[tokio::test]
async fn the_step_routes_answer_409_on_a_repeated_step_whose_items_have_their_own_routes() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1 FAKE_SLEEP")]);
    let id = setup.run_items_with(&block, "", "gate: true").await;
    setup
        .wait_for(id, "t1 to run", |detail| {
            row(detail, "implement")["items"][0]["status"] == "running"
        })
        .await;

    let expected = "step \"implement\" repeats: act on one of its items";
    let answers = [
        setup.approve(id, "implement").await,
        setup.refuse(id, "implement", "comment").await,
        setup.done(id, "implement").await,
        setup.reopen(id, "implement").await,
        setup.takeover(id, "implement").await,
        setup.retry(id, "implement").await,
    ];
    for (index, (status, body)) in answers.iter().enumerate() {
        assert_eq!(*status, StatusCode::CONFLICT, "route {index}: {body}");
        assert_eq!(body, expected, "route {index}");
    }
    // An unknown step is still a 404, and an empty comment on a repeated
    // step is not what is wrong with the request.
    let (status, body) = setup.approve(id, "nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = setup.refuse(id, "implement", "").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // Nothing changed: the item still runs and goes on to its own gate.
    let detail = setup
        .wait_for(id, "the gate of t1", |detail| {
            item_row(detail, "implement", "t1")["waiting_for"] == "gate"
        })
        .await;
    assert_eq!(item_statuses(&detail, "implement"), ["waiting"]);
}

#[tokio::test]
async fn an_item_without_a_marked_reply_fails_like_a_step_without_one() {
    // No Reply at all, or a Reply that gives no deliverable.
    for marker in ["FAKE_NO_REPLY", "FAKE_UNMARKED"] {
        let setup = Setup::faked().await;
        let block = items_block(&[
            ("t1", &[], &format!("do t1 {marker}")),
            ("t2", &["t1"], "do t2"),
        ]);
        let id = setup.run_items(&block, "").await;

        let detail = setup.finished(id).await;

        assert_eq!(detail["status"], "failed", "{marker}: {detail:#}");
        assert_eq!(
            item_statuses(&detail, "implement"),
            ["failed", "pending"],
            "{marker}"
        );
        let t1 = item_row(&detail, "implement", "t1");
        assert_eq!(t1["failure"], NO_MARKED_REPLY, "{marker}");
        assert_eq!(t1["deliverable"], Value::Null, "{marker}");
    }
}

#[tokio::test]
async fn an_items_block_outside_the_deliverable_tags_fails_the_upstream_step() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1")]);
    let marker = setup.reply_marker("outside", &block);
    let id = setup
        .run(&[
            step_with(
                "tickets",
                "omp",
                &format!("do tickets FAKE_ITEMS_OUTSIDE {marker}"),
                "",
            ),
            step_with("implement", "omp", "do implement", "for_each: tickets"),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    let tickets = row(&detail, "tickets");
    assert_eq!(tickets["status"], "failed");
    let failure = tickets["failure"].as_str().unwrap();
    assert!(failure.starts_with("invalid items block: "), "{failure}");
    // What is kept is what the tags hold, not the block outside them.
    assert_eq!(tickets["deliverable"], "The list is below.");
    assert_eq!(row(&detail, "implement")["items"], Value::Null);
}

#[tokio::test]
async fn the_items_are_frozen_when_the_upstream_step_is_done_whatever_its_session_writes_later() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1 FAKE_SLEEP"), ("t2", &[], "do t2")]);
    let id = setup.run_items(&block, "").await;
    let detail = setup
        .wait_for(id, "t1 to run", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "running"
        })
        .await;

    // The upstream session writes another list, which the Archive indexes.
    let session = session_id(&detail, "tickets");
    let rewritten = items_block(&[("other", &[], "REWRITTEN")]);
    let line = json!({
        "type": "message", "id": "a9", "parentId": "a1",
        "timestamp": "2026-09-20T10:20:00.000Z",
        "message": {
            "role": "assistant",
            "content": [{ "type": "text", "text": rewritten }],
            "api": "anthropic-messages", "provider": "fake", "model": "fake-model",
            "usage": { "input": 1, "output": 1, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 2,
                       "cost": { "input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0 } },
            "stopReason": "stop"
        }
    });
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(setup.omp_session_file(&session))
        .unwrap();
    writeln!(file, "{line}").unwrap();
    drop(file);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let conn = archive::open_read_only(&setup.db_path).unwrap();
        let outcome = archive::read_session(&conn, Source::Omp.adapter(), &session).unwrap();
        let indexed = matches!(
            &outcome,
            archive::SessionReadOutcome::Found(found)
                if encordia_core::execution::main_replies(found)
                    .last()
                    .is_some_and(|reply| reply.contains("REWRITTEN"))
        );
        if indexed {
            break;
        }
        assert!(Instant::now() < deadline, "the new reply was never indexed");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(item_ids(&detail, "implement"), ["t1", "t2"]);
    assert_eq!(deliverable(&detail, "tickets"), block.trim_end());
}

#[tokio::test]
async fn the_session_rows_and_detail_of_an_item_carry_its_step_and_item() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1")]);
    let id = setup.run_items(&block, "").await;
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");

    let (_, all) = setup.get("/api/sessions").await;
    let (_, project) = setup
        .get(&format!("/api/projects/{}", setup.project_id))
        .await;
    let item_session = item_row(&detail, "implement", "t1")["session"]["session_id"]
        .as_str()
        .unwrap()
        .to_string();
    let step_session = session_id(&detail, "tickets");
    for (session, source, item_id) in [
        (&item_session, "omp", json!("t1")),
        (&step_session, "omp", Value::Null),
    ] {
        let step = if item_id.is_null() {
            "tickets"
        } else {
            "implement"
        };
        let expected =
            json!({ "id": id, "name": detail["name"], "step_id": step, "item_id": item_id });
        for (what, list) in [
            ("GET /api/sessions", &all),
            ("project page", &project["sessions"]),
        ] {
            let listed = list
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["session_id"] == session.as_str())
                .unwrap_or_else(|| panic!("{what} lacks {session}"));
            assert_eq!(listed["workflow"], expected, "{what}");
        }
        let (status, archived) = setup
            .get(&format!("/api/sessions/{source}/{session}"))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(archived["workflow"], expected);
    }
}

#[tokio::test]
async fn resuming_the_session_of_a_running_item_answers_409_naming_the_item() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1 FAKE_HANG")]);
    let id = setup.run_items(&block, "").await;
    let detail = setup
        .wait_for(id, "t1 to have a session", |detail| {
            maybe_item(detail, "implement", "t1")["session"].is_object()
        })
        .await;
    let session = item_row(&detail, "implement", "t1")["session"]["session_id"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, body) = setup.resume_session("omp", &session).await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains("item \"t1\" of step \"implement\""), "{body}");
    assert_eq!(setup.terminal_count().await, 0);
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[tokio::test]
async fn this_repositorys_feature_impl_template_launches_with_its_repeated_step() {
    let setup = Setup::new().await;
    let template = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../.encordia/workflows/feature-impl.yaml");
    setup.write_template("feature-impl", &std::fs::read_to_string(template).unwrap());
    for skill in [
        "workflow-step",
        "preflight",
        "to-tickets",
        "start-branch",
        "implement-ticket",
        "tdd",
        "project-checks",
        "branch-review",
        "code-review",
        "open-pr",
        "cleanup-after-merge",
    ] {
        setup.write_skill(skill);
    }
    // `implement` is parallel: launching needs a real git repository.
    setup.git_init();

    let (status, body) = setup
        .launch(json!({ "template": "feature-impl", "workflow_inputs": { "spec-issue": "123" } }))
        .await;

    assert_eq!(status, StatusCode::CREATED, "{body}");
    let detail = setup.detail(json_of(&body)["id"].as_i64().unwrap()).await;
    assert_eq!(row(&detail, "implement")["step"]["for_each"], "tickets");
    assert_eq!(row(&detail, "implement")["step"]["parallel"], true);
    assert_eq!(row(&detail, "implement")["items"], Value::Null);
}

#[tokio::test]
async fn the_rows_of_a_step_and_of_its_items_list_the_earlier_sessions_with_what_replaced_them() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1")]);
    let id = setup.run_items(&block, "").await;
    setup.finished(id).await;
    let conn = rusqlite::Connection::open(&setup.db_path).unwrap();
    for (step, item, session, replaced_by, failure) in [
        ("tickets", None, "old-step", "retry", Some("exit code 3")),
        ("implement", Some("t1"), "old-item", "resume", None),
    ] {
        conn.execute(
            "INSERT INTO workflow_sessions
                 (workflow_id, step_id, item_id, source, session_id, started_at,
                  replaced_at, replaced_by, failure)
             VALUES (?1, ?2, ?3, 'omp', ?4, '2026-09-20T09:00:00Z',
                     '2026-09-20T09:05:00Z', ?5, ?6)",
            rusqlite::params![id, step, item, session, replaced_by, failure],
        )
        .unwrap();
    }

    let detail = setup.detail(id).await;

    assert_eq!(
        row(&detail, "tickets")["earlier_sessions"],
        json!([{
            "session": { "source": "omp", "session_id": "old-step" },
            "started_at": "2026-09-20T09:00:00Z",
            "replaced_at": "2026-09-20T09:05:00Z",
            "replaced_by": "retry",
            "failure": "exit code 3",
        }])
    );
    assert_eq!(
        item_row(&detail, "implement", "t1")["earlier_sessions"],
        json!([{
            "session": { "source": "omp", "session_id": "old-item" },
            "started_at": "2026-09-20T09:00:00Z",
            "replaced_at": "2026-09-20T09:05:00Z",
            "replaced_by": "resume",
            "failure": null,
        }])
    );
    assert_eq!(row(&detail, "implement")["earlier_sessions"], json!([]));
    // The current session is still the one that ran, not an earlier one.
    assert!(item_row(&detail, "implement", "t1")["session"]["session_id"].is_string());
}

// --- Repeated steps (ticket #129, spec #123): one gate per item.

#[tokio::test]
async fn a_gated_repeated_step_asks_one_gate_per_item_and_the_next_item_waits_for_the_approval() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    let id = setup.run_items_with(&block, "", "gate: true").await;

    // t1 ended: it waits for its gate and holds the step.
    let first = setup
        .wait_for(id, "the gate of t1", |detail| {
            maybe_item(detail, "implement", "t1")["waiting_for"] == "gate"
        })
        .await;
    assert_eq!(first["status"], "waiting");
    let step = row(&first, "implement");
    assert_eq!(step["status"], "waiting");
    assert_eq!(step["waiting_for"], Value::Null);
    assert_eq!(step["deliverable"], Value::Null);
    assert_eq!(item_statuses(&first, "implement"), ["waiting", "pending"]);
    assert!(item_row(&first, "implement", "t1")["deliverable"].is_string());
    assert_eq!(row(&first, "review")["status"], "pending");
    // The next item does not start while t1 is not approved.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let still = setup.detail(id).await;
    assert_eq!(item_statuses(&still, "implement"), ["waiting", "pending"]);
    assert_eq!(item_row(&still, "implement", "t2")["session"], Value::Null);

    let (status, body) = setup.approve_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // t1 is done, t2 ran and now waits for its own gate.
    let second = setup
        .wait_for(id, "the gate of t2", |detail| {
            maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;
    assert_eq!(item_statuses(&second, "implement"), ["done", "waiting"]);
    assert_eq!(row(&second, "implement")["status"], "waiting");
    assert_eq!(row(&second, "review")["status"], "pending");
    assert!(
        at(&item_row(&second, "implement", "t2")["started_at"])
            >= at(&item_row(&second, "implement", "t1")["ended_at"])
    );

    // Approving the last item completes the step and starts what needs it.
    let (status, body) = setup.approve_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(item_statuses(&detail, "implement"), ["done", "done"]);
    let implement = row(&detail, "implement");
    assert_eq!(implement["status"], "done");
    assert_eq!(implement["waiting_for"], Value::Null);
    let expected = ["t1", "t2"]
        .iter()
        .map(|item| {
            let text = item_row(&detail, "implement", item)["deliverable"]
                .as_str()
                .unwrap();
            format!("#### {item}\n\n{text}")
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    assert_eq!(deliverable(&detail, "implement"), expected);
    assert!(
        deliverable(&detail, "review").contains(&format!("### implement\n\n{expected}")),
        "{}",
        deliverable(&detail, "review")
    );
    assert!(
        at(&row(&detail, "review")["started_at"])
            >= at(&item_row(&detail, "implement", "t2")["ended_at"])
    );
}

#[tokio::test]
async fn refusing_an_items_gate_resumes_its_session_with_the_comment_and_asks_again_before_the_next_item()
 {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    let id = setup.run_items_with(&block, "", "gate: true").await;
    let first = setup
        .wait_for(id, "the gate of t1", |detail| {
            maybe_item(detail, "implement", "t1")["waiting_for"] == "gate"
        })
        .await;
    let old = item_row(&first, "implement", "t1")["deliverable"].clone();
    let session = item_row(&first, "implement", "t1")["session"].clone();
    let session_id = session["session_id"].as_str().unwrap().to_string();

    let (status, body) = setup
        .refuse_item(id, "implement", "t1", "make it shorter")
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let second = setup
        .wait_for(id, "the reworked deliverable of t1", |detail| {
            let t1 = maybe_item(detail, "implement", "t1");
            t1["waiting_for"] == "gate" && t1["deliverable"] != old
        })
        .await;
    // The same item, the same session, resumed with the item's own flags
    // and the comment; the gate is asked again and t2 has not started.
    assert_eq!(item_statuses(&second, "implement"), ["waiting", "pending"]);
    let t1 = item_row(&second, "implement", "t1");
    assert_eq!(t1["session"], session);
    assert_eq!(t1["failure"], Value::Null);
    assert_eq!(t1["earlier_sessions"], json!([]));
    let text = t1["deliverable"].as_str().unwrap();
    assert!(
        text.starts_with(&format!(
            "args: -p --mode json --resume={session_id} --model m-implement --thinking low\n"
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!("\ncwd:{}\n", setup.repo.display())),
        "{text}"
    );
    assert!(text.ends_with("\nprompt:\nmake it shorter\nend"), "{text}");
    assert_eq!(item_row(&second, "implement", "t2")["session"], Value::Null);

    // Approving takes the reworked deliverable, not the refused one.
    let (status, _) = setup.approve_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    setup
        .wait_for(id, "the gate of t2", |detail| {
            maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;
    let (status, _) = setup.approve_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    let implement = deliverable(&detail, "implement");
    assert!(
        implement.contains("prompt:\nmake it shorter\nend"),
        "{implement}"
    );
    assert!(!implement.contains(old.as_str().unwrap()), "{implement}");
}

#[tokio::test]
async fn a_refused_item_whose_resume_fails_is_failed_and_the_independent_next_item_goes_on() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    let id = setup.run_items_with(&block, "", "gate: true").await;
    setup
        .wait_for(id, "the gate of t1", |detail| {
            maybe_item(detail, "implement", "t1")["waiting_for"] == "gate"
        })
        .await;

    let (status, body) = setup
        .refuse_item(id, "implement", "t1", "FAKE_EXIT_3 redo")
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // t1 failed; t2 does not need it, so it runs and asks its own gate.
    let detail = setup
        .wait_for(id, "the gate of t2", |detail| {
            maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;
    assert_eq!(item_statuses(&detail, "implement"), ["failed", "waiting"]);
    assert_eq!(
        item_row(&detail, "implement", "t1")["failure"],
        "exit code 3"
    );
    assert_eq!(row(&detail, "implement")["status"], "waiting");
    let (status, _) = setup.approve_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, body) = setup.approve_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert_eq!(row(&detail, "implement")["status"], "failed");
    assert_eq!(item_statuses(&detail, "implement"), ["failed", "done"]);
    assert_eq!(row(&detail, "review")["status"], "pending");
}

#[tokio::test]
async fn deciding_an_item_answers_409_unless_it_waits_for_a_gate_and_404_for_an_unknown_item() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1 FAKE_SLEEP")]);
    let id = setup.run_items_with(&block, "", "gate: true").await;

    // While the item runs.
    setup
        .wait_for(id, "t1 to run", |detail| {
            row(detail, "implement")["items"][0]["status"] == "running"
        })
        .await;
    let (status, body) = setup.approve_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::CONFLICT, "approve, running: {body}");
    let (status, body) = setup.refuse_item(id, "implement", "t1", "comment").await;
    assert_eq!(status, StatusCode::CONFLICT, "refuse, running: {body}");
    // An item is not a step, and the Workflow must exist.
    let (status, body) = setup.approve(id, "t1").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = setup.approve_item(id + 100, "implement", "t1").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    setup
        .wait_for(id, "the gate of t1", |detail| {
            item_row(detail, "implement", "t1")["waiting_for"] == "gate"
        })
        .await;
    let (status, _) = setup.approve_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    // Done: decided once.
    let (status, body) = setup.approve_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::CONFLICT, "approve, done: {body}");
    let (status, body) = setup.refuse_item(id, "implement", "t1", "comment").await;
    assert_eq!(status, StatusCode::CONFLICT, "refuse, done: {body}");
}

// --- Item routes (ticket #163, spec #138): actions addressed to an item.

impl Setup {
    /// `POST /api/workflows/{id}/steps/{step}/items/{item}/{action}`.
    async fn item_action(
        &self,
        id: i64,
        step: &str,
        item: &str,
        action: &str,
        body: Option<Value>,
    ) -> (StatusCode, String) {
        self.send(
            "POST",
            &format!("/api/workflows/{id}/steps/{step}/items/{item}/{action}"),
            body,
        )
        .await
    }

    async fn approve_item(&self, id: i64, step: &str, item: &str) -> (StatusCode, String) {
        self.item_action(id, step, item, "approve", None).await
    }

    async fn refuse_item(
        &self,
        id: i64,
        step: &str,
        item: &str,
        comment: &str,
    ) -> (StatusCode, String) {
        let body = Some(json!({ "comment": comment }));
        self.item_action(id, step, item, "refuse", body).await
    }

    async fn done_item(&self, id: i64, step: &str, item: &str) -> (StatusCode, String) {
        self.item_action(id, step, item, "done", None).await
    }

    async fn reopen_item(&self, id: i64, step: &str, item: &str) -> (StatusCode, String) {
        self.item_action(id, step, item, "reopen", None).await
    }

    async fn takeover_item(&self, id: i64, step: &str, item: &str) -> (StatusCode, String) {
        self.item_action(id, step, item, "takeover", None).await
    }

    async fn retry_item(&self, id: i64, step: &str, item: &str) -> (StatusCode, String) {
        self.item_action(id, step, item, "retry", None).await
    }
}

#[tokio::test]
async fn the_item_routes_decide_by_the_items_own_state_and_answer_404_for_what_does_not_exist() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    let id = setup
        .run_items_with(&block, "gate: true", "gate: true")
        .await;
    setup.waiting(id, "tickets").await;

    // The items are not frozen yet: no item to address.
    let (status, body) = setup.approve_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "approve, not frozen: {body}");
    let (status, body) = setup.retry_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "retry, not frozen: {body}");

    let (status, body) = setup.approve(id, "tickets").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let first = setup
        .wait_for(id, "the gate of t1", |detail| {
            item_row(detail, "implement", "t1")["waiting_for"] == "gate"
        })
        .await;

    // Each item row carries what its actions need: t1 waits for its gate,
    // the others offer nothing.
    let t1 = item_row(&first, "implement", "t1");
    assert_eq!(t1["waiting_for"], "gate");
    assert_eq!(t1["can_take_over"], true);
    assert_eq!(t1["can_retry"], false);
    assert_eq!(t1["terminal"], Value::Null);
    let t2 = item_row(&first, "implement", "t2");
    assert_eq!(t2["status"], "pending");
    assert_eq!(t2["waiting_for"], Value::Null);
    assert_eq!(t2["can_take_over"], false);
    assert_eq!(t2["can_retry"], false);
    assert_eq!(t2["terminal"], Value::Null);

    // The item's own status decides, not which item is the step's current.
    let (status, body) = setup.approve_item(id, "implement", "t2").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "approve a pending item: {body}"
    );
    let (status, body) = setup.refuse_item(id, "implement", "t2", "comment").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "refuse a pending item: {body}"
    );
    let (status, body) = setup.done_item(id, "implement", "t1").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "done, waiting for a gate: {body}"
    );
    let (status, body) = setup.reopen_item(id, "implement", "t1").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "reopen, waiting for a gate: {body}"
    );
    let (status, body) = setup.retry_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::CONFLICT, "retry, not failed: {body}");
    let (status, body) = setup.takeover_item(id, "implement", "t2").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "takeover a pending item: {body}"
    );
    let (status, body) = setup.refuse_item(id, "implement", "t1", "  ").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "blank comment: {body}");

    // An unknown item, step or Workflow, and a step that does not repeat.
    let (status, body) = setup.approve_item(id, "implement", "t9").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "unknown item: {body}");
    let (status, body) = setup.approve_item(id, "nope", "t1").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "unknown step: {body}");
    let (status, body) = setup.approve_item(id, "tickets", "t1").await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a step with no items: {body}"
    );
    let (status, body) = setup.approve_item(id + 100, "implement", "t1").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "unknown workflow: {body}");
    let (status, body) = setup.item_action(id, "implement", "t1", "nope", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "unknown action: {body}");

    // Approving t1 by its route: t1 is done, t2 asks its own gate.
    let (status, body) = setup.approve_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let second = setup
        .wait_for(id, "the gate of t2", |detail| {
            item_row(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;
    assert_eq!(item_statuses(&second, "implement"), ["done", "waiting"]);
    let t1 = item_row(&second, "implement", "t1");
    assert_eq!(t1["waiting_for"], Value::Null);
    assert_eq!(t1["can_take_over"], false);
    let (status, body) = setup.approve_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::CONFLICT, "approve a done item: {body}");

    let (status, body) = setup.approve_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
}

#[tokio::test]
async fn the_item_routes_take_over_and_reopen_the_item_they_name() {
    let setup = Setup::faked().await;
    let block = items_block(&[
        ("t1", &[], "do t1"),
        ("t2", &[], "do t2 FAKE_EXIT_LATE"),
        ("t3", &["t2"], "do t3"),
    ]);
    let marker = setup.reply_marker("items", &block);
    let id = setup
        .run(&[
            step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
            step_with(
                "implement",
                "omp",
                "do implement",
                "for_each: tickets\npermissions: edits",
            ),
        ])
        .await;
    let failed = setup.finished(id).await;
    assert_eq!(
        item_statuses(&failed, "implement"),
        ["done", "failed", "pending"]
    );

    // t2 failed with a session: it offers Take over and Retry; the done and
    // pending items offer nothing.
    let t2 = item_row(&failed, "implement", "t2");
    assert_eq!(t2["waiting_for"], Value::Null);
    assert_eq!(t2["can_take_over"], true);
    assert_eq!(t2["can_retry"], true);
    assert_eq!(t2["terminal"], Value::Null);
    for item in ["t1", "t3"] {
        let row = item_row(&failed, "implement", item);
        assert_eq!(row["can_take_over"], false, "{item}");
        assert_eq!(row["can_retry"], false, "{item}");
    }
    let (status, body) = setup.takeover_item(id, "implement", "t3").await;
    assert_eq!(status, StatusCode::CONFLICT, "takeover t3: {body}");
    let (status, body) = setup.retry_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::CONFLICT, "retry t1: {body}");

    let (status, body) = setup.takeover_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    let detail = setup
        .wait_for(id, "t2's Terminal to run", |detail| {
            item_row(detail, "implement", "t2")["terminal"]["id"] == terminal.as_str()
        })
        .await;
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["status"], "waiting");
    assert_eq!(t2["waiting_for"], "user");
    assert_eq!(t2["can_take_over"], false);
    assert_eq!(t2["can_retry"], false);
    assert_eq!(t2["terminal"]["state"], "running");
    assert_eq!(
        item_row(&detail, "implement", "t1")["terminal"],
        Value::Null
    );

    // Reopen answers the Terminal that still runs; t1 is done, nothing to reopen.
    let (status, body) = setup.reopen_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json_of(&body)["terminal_id"], terminal.as_str());
    let (status, body) = setup.reopen_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::CONFLICT, "reopen t1: {body}");
    let (status, body) = setup.done_item(id, "implement", "t3").await;
    assert_eq!(status, StatusCode::CONFLICT, "done t3: {body}");

    // Step done on t2 ends it; t3, which needs it, then runs on its own.
    setup.type_line(&terminal, "reply_marked the finished t2");
    setup.session_file_holds("the finished t2").await;
    let (status, body) = setup.done_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "done", "done"]
    );
}

#[tokio::test]
async fn a_refused_upstream_step_whose_corrected_deliverable_is_invalid_fails_with_the_errors_before_its_gate_is_asked_again()
 {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1")]);
    let id = setup.run_items(&block, "gate: true").await;
    setup.waiting(id, "tickets").await;

    // The resume replies with an echo of the comment: no items block.
    let (status, body) = setup.refuse(id, "tickets", "drop the list").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "failed", "{detail:#}");
    let tickets = row(&detail, "tickets");
    assert_eq!(tickets["status"], "failed");
    assert_eq!(tickets["waiting_for"], Value::Null);
    let failure = tickets["failure"].as_str().unwrap();
    assert!(failure.starts_with("invalid items block: "), "{failure}");
    assert!(failure.contains("items"), "{failure}");
    // The deliverable shown is the corrected one the errors are about, not
    // the refused list.
    let shown = tickets["deliverable"].as_str().unwrap();
    assert!(shown.contains("drop the list"), "{shown}");
    assert!(!shown.contains("id: t1"), "{shown}");
    assert_eq!(row(&detail, "implement")["status"], "pending");
    assert_eq!(row(&detail, "implement")["items"], Value::Null);
    assert_eq!(row(&detail, "review")["status"], "pending");
    // It is no longer waiting: the gate cannot be decided.
    let (status, _) = setup.approve(id, "tickets").await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_refused_upstream_step_whose_corrected_items_block_is_valid_freezes_the_corrected_items()
{
    let setup = Setup::faked().await;
    let block = items_block(&[("old", &[], "do old")]);
    let id = setup.run_items(&block, "gate: true").await;
    setup.waiting(id, "tickets").await;

    let corrected = items_block(&[("new1", &[], "do new1"), ("new2", &["new1"], "do new2")]);
    let (status, body) = setup.refuse(id, "tickets", &corrected).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup
        .wait_for(id, "the corrected deliverable", |detail| {
            deliverable_contains(detail, "tickets", "new1")
        })
        .await;
    assert_eq!(row(&setup.detail(id).await, "tickets")["status"], "waiting");

    let (status, body) = setup.approve(id, "tickets").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(item_ids(&detail, "implement"), ["new1", "new2"]);
}

// --- Repeated steps (ticket #130, spec #123): interactive items, Reopen and
// Take over on the current item, the Terminal link, and "Step done" on an
// upstream step whose items block is invalid.

impl Setup {
    /// Runs `tickets` (oh-my-pi, replying with `block`), then `implement`
    /// once per item of its deliverable in a step Terminal of `source`
    /// (`repeated_extra` lines after its prompt), then `review` (oh-my-pi),
    /// which needs `implement`.
    async fn run_interactive_items(&self, source: &str, block: &str, repeated_extra: &str) -> i64 {
        let marker = self.reply_marker("items", block);
        self.run(&[
            step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
            tui_step(
                "implement",
                source,
                "do implement",
                &format!("for_each: tickets\n{repeated_extra}"),
            ),
            step_with("review", "omp", "do review", "needs: [implement]"),
        ])
        .await
    }

    /// The Workflow once `item` of `implement` waits for the user in its
    /// Terminal, with its session.
    async fn waiting_on_item(&self, id: i64, item: &str) -> Value {
        self.wait_for(
            id,
            &format!("item {item} to wait in its Terminal"),
            |detail| {
                let row = maybe_item(detail, "implement", item);
                row["status"] == "waiting"
                    && row["terminal"].is_object()
                    && row["session"].is_object()
            },
        )
        .await
    }

    /// The Workflow once item `item` of `implement` runs the Terminal
    /// `terminal_id`.
    async fn item_running_in(&self, id: i64, item: &str, terminal_id: &str) -> Value {
        self.wait_for(id, "the item's Terminal to run", |detail| {
            let terminal = &maybe_item(detail, "implement", item)["terminal"];
            terminal["id"] == terminal_id && terminal["state"] == "running"
        })
        .await
    }

    /// Types `exit 0` into the Terminal of item `item` of `implement` and
    /// waits until it shows as exited. The Source wrote its session before,
    /// as a resume needs it.
    async fn exit_item_source(&self, id: i64, item: &str, source: &str) -> String {
        let detail = self.waiting_on_item(id, item).await;
        self.replies(source, &item_session_id(&detail, "implement", item), 1)
            .await;
        let terminal_id = item_terminal_id(&detail, "implement", item);
        self.type_line(&terminal_id, "exit 0");
        self.wait_for(id, "the Terminal to be exited", |detail| {
            maybe_item(detail, "implement", item)["terminal"]["state"] == "exited"
        })
        .await;
        terminal_id
    }

    /// Types `text` as a Reply into Terminal `terminal_id`, waits until the
    /// Source wrote it and ends item `item` of `implement` with "Step done".
    async fn say_and_end(&self, id: i64, item: &str, terminal_id: &str, text: &str) {
        self.type_line(terminal_id, &format!("reply_marked {text}"));
        self.session_file_holds(text).await;
        let (status, body) = self.done_item(id, "implement", item).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }

    /// Types a Marked reply holding `text`, which may span lines, into
    /// Terminal `terminal_id` and waits until the Source wrote the word
    /// `mark`.
    async fn say_file(&self, terminal_id: &str, name: &str, text: &str, mark: &str) {
        let marked = format!("<deliverable>\n{text}</deliverable>\n");
        self.say_raw_file(terminal_id, name, &marked, mark).await;
    }

    /// Types a Reply that is exactly the contents `text` of a file, which
    /// may span lines, into Terminal `terminal_id` and waits until the
    /// Source wrote the word `mark`.
    async fn say_raw_file(&self, terminal_id: &str, name: &str, text: &str, mark: &str) {
        let dir = self.repo.parent().unwrap().join("replies");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        self.type_line(terminal_id, &format!("reply_file {}", path.display()));
        self.session_file_holds(mark).await;
    }
}

/// The link a Terminal or session of item `item` of `implement` carries.
fn item_link(id: i64, detail: &Value, item: &str) -> Value {
    json!({ "id": id, "name": detail["name"], "step_id": "implement", "item_id": item })
}

#[tokio::test]
async fn an_interactive_repeated_step_opens_one_terminal_per_item_and_step_done_opens_the_next() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let block = items_block(&[("t1", &[], "do t1"), ("t2", &["t1"], "do t2")]);
        let id = setup.run_interactive_items(source, &block, "").await;

        // t1 waits for the user in its Terminal, which names the item and
        // holds the step's prompt and the item's section.
        let first = setup.waiting_on_item(id, "t1").await;
        assert_eq!(first["status"], "waiting", "{source}: {first:#}");
        let t1 = item_row(&first, "implement", "t1");
        assert_eq!(t1["waiting_for"], "user", "{source}");
        assert_eq!(t1["can_take_over"], false, "{source}");
        assert_eq!(t1["terminal"]["state"], "running", "{source}");
        assert_eq!(
            item_statuses(&first, "implement"),
            ["waiting", "pending"],
            "{source}"
        );
        assert_eq!(row(&first, "review")["status"], "pending", "{source}");
        let first_terminal = item_terminal_id(&first, "implement", "t1");
        let first_session = item_session_id(&first, "implement", "t1");
        let terminal = setup.terminal(&first_terminal).await;
        assert_eq!(
            terminal["workflow"],
            item_link(id, &first, "t1"),
            "{source}"
        );
        assert_eq!(terminal["cwd"], setup.repo.to_str().unwrap(), "{source}");
        assert_eq!(setup.terminal_count().await, 1, "{source}");
        let replies = setup.replies(source, &first_session, 1).await;
        let reply = replies.last().unwrap();
        assert!(reply.contains("\n\ndo implement"), "{reply}");
        assert!(
            reply.contains(&format!("### tickets\n\n{}", block.trim_end())),
            "{reply}"
        );
        assert!(
            reply.ends_with("\n\n## Item t1\n\ndo t1\nend\n</deliverable>"),
            "{source}: {reply}"
        );
        assert_eq!(reply.matches("## Item ").count(), 1, "{reply}");
        // The Source's own interface: no print flags.
        assert!(!reply.contains("args: -p"), "{source}: {reply}");
        // The session carries the link too.
        let (_, archived) = setup
            .get(&format!("/api/sessions/{source}/{first_session}"))
            .await;
        assert_eq!(
            archived["workflow"],
            item_link(id, &first, "t1"),
            "{source}"
        );
        assert_eq!(archived["launched"], false, "{source}");
        let pid = setup.hanging(1).await[0];

        // Step done ends the item: its last Marked reply is its deliverable, its
        // Terminal is closed, the next item's one opens.
        setup
            .say_and_end(id, "t1", &first_terminal, "the work of t1")
            .await;
        let second = setup.waiting_on_item(id, "t2").await;

        assert_eq!(second["status"], "waiting", "{source}: {second:#}");
        assert_eq!(
            item_statuses(&second, "implement"),
            ["done", "waiting"],
            "{source}"
        );
        let done = item_row(&second, "implement", "t1");
        assert_eq!(done["deliverable"], "the work of t1", "{source}");
        assert_eq!(done["session"]["session_id"], first_session.as_str());
        assert!(at(&done["ended_at"]) >= at(&done["started_at"]));
        assert!(
            at(&item_row(&second, "implement", "t2")["started_at"]) >= at(&done["ended_at"]),
            "{source}"
        );
        assert_eq!(row(&second, "implement")["deliverable"], Value::Null);
        assert_eq!(row(&second, "review")["status"], "pending", "{source}");
        let second_terminal = item_terminal_id(&second, "implement", "t2");
        assert_ne!(second_terminal, first_terminal, "{source}");
        let (status, _) = setup.get(&format!("/api/terminals/{first_terminal}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{source}");
        assert_eq!(setup.terminal_count().await, 1, "{source}");
        setup.wait_gone(pid).await;
        assert_eq!(
            setup.terminal(&second_terminal).await["workflow"],
            item_link(id, &second, "t2"),
            "{source}"
        );
        let second_session = item_session_id(&second, "implement", "t2");
        assert_ne!(second_session, first_session, "{source}");
        let replies = setup.replies(source, &second_session, 1).await;
        assert!(
            replies
                .last()
                .unwrap()
                .ends_with("\n\n## Item t2\n\ndo t2\nend\n</deliverable>"),
            "{source}: {replies:?}"
        );

        // Ending the last item ends the step, which starts what needs it.
        setup
            .say_and_end(id, "t2", &second_terminal, "the work of t2")
            .await;
        let detail = setup.finished(id).await;

        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        assert_eq!(
            item_statuses(&detail, "implement"),
            ["done", "done"],
            "{source}"
        );
        let expected = "#### t1\n\nthe work of t1\n\n#### t2\n\nthe work of t2";
        assert_eq!(deliverable(&detail, "implement"), expected, "{source}");
        assert!(
            deliverable(&detail, "review").contains(&format!("### implement\n\n{expected}")),
            "{source}"
        );
        let detail = setup
            .wait_for(id, "the last Terminal to be closed", |detail| {
                item_row(detail, "implement", "t2")["terminal"].is_null()
            })
            .await;
        assert_eq!(detail["status"], "done", "{source}");
        assert_eq!(setup.terminal_count().await, 0, "{source}");
    }
}

#[tokio::test]
async fn step_done_on_an_interactive_upstream_step_with_an_invalid_items_block_answers_409_with_the_errors_and_keeps_it_waiting()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            tui_step("tickets", "omp", "do tickets", ""),
            step_with("implement", "omp", "do implement", "for_each: tickets"),
        ])
        .await;
    let detail = setup.waiting_with_terminal(id, "tickets").await;
    let terminal = terminal_id(&detail, "tickets");
    let session = session_id(&detail, "tickets");
    // Its last Reply says there is no list yet: no items block.
    setup.replies("omp", &session, 1).await;
    setup.type_line(&terminal, "reply_marked no list to give yet");
    setup.session_file_holds("no list to give yet").await;

    let (status, body) = setup.done(id, "tickets").await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains("items"), "{body}");
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "waiting", "{detail:#}");
    let tickets = row(&detail, "tickets");
    assert_eq!(tickets["status"], "waiting");
    assert_eq!(tickets["waiting_for"], "user");
    assert_eq!(tickets["deliverable"], Value::Null);
    assert_eq!(tickets["failure"], Value::Null);
    assert_eq!(tickets["terminal"]["id"], terminal.as_str());
    assert_eq!(tickets["terminal"]["state"], "running");
    assert_eq!(row(&detail, "implement")["status"], "pending");
    assert_eq!(row(&detail, "implement")["items"], Value::Null);

    // The user asks the agent to fix it in the same session: every error of
    // the new block is reported at once, the step still waiting.
    let broken = "```items\n- id: t1\n  oops: MARK1\n- id: t2\n```\n";
    setup.say_file(&terminal, "broken", broken, "MARK1").await;
    let (status, body) = setup.done(id, "tickets").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    for part in ["line 2:", "oops", "line 3:", "prompt"] {
        assert!(body.contains(part), "{part:?} is in {body:?}");
    }
    let detail = setup.detail(id).await;
    assert_eq!(row(&detail, "tickets")["status"], "waiting");
    assert_eq!(row(&detail, "tickets")["deliverable"], Value::Null);
    assert_eq!(row(&detail, "tickets")["terminal"]["id"], terminal.as_str());
    assert_eq!(row(&detail, "implement")["items"], Value::Null);
    assert_eq!(setup.terminal_count().await, 1);

    // A valid block outside the tags is no block: the last Marked reply is
    // the one that says where the list is.
    let outside = format!(
        "<deliverable>\nThe list is below.\n</deliverable>\n{}",
        items_block(&[("t1", &[], "do t1 MARK3")])
    );
    setup
        .say_raw_file(&terminal, "outside", &outside, "MARK3")
        .await;
    let (status, body) = setup.done(id, "tickets").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains("items"), "{body}");
    let detail = setup.detail(id).await;
    assert_eq!(row(&detail, "tickets")["status"], "waiting");
    assert_eq!(row(&detail, "implement")["items"], Value::Null);

    // A valid block ends it: the items are frozen, the repeated step runs.
    let block = items_block(&[("t1", &[], "do t1 MARK2"), ("t2", &["t1"], "do t2")]);
    setup.say_file(&terminal, "valid", &block, "MARK2").await;
    let (status, body) = setup.done(id, "tickets").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(deliverable(&detail, "tickets"), block.trim_end());
    assert_eq!(item_ids(&detail, "implement"), ["t1", "t2"]);
    assert_eq!(item_statuses(&detail, "implement"), ["done", "done"]);
    setup
        .wait_for(id, "the Terminal to be closed", |detail| {
            row(detail, "tickets")["terminal"].is_null()
        })
        .await;
    assert_eq!(setup.terminal_count().await, 0);
}

#[tokio::test]
async fn step_done_on_a_taken_over_upstream_step_with_an_invalid_items_block_answers_409_and_keeps_it_waiting()
 {
    let setup = Setup::faked().await;
    // The upstream step fails on its invalid block; the user takes it over.
    let id = setup
        .run_items("```items\n- id: t1\n  prompt: MARK1\n  extra: 1\n```\n", "")
        .await;
    let failed = setup.finished(id).await;
    assert_eq!(row(&failed, "tickets")["status"], "failed", "{failed:#}");
    let (status, body) = setup.takeover(id, "tickets").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    let detail = setup.running_in(id, "tickets", &terminal).await;
    let failure = row(&detail, "tickets")["failure"].clone();
    assert!(
        failure
            .as_str()
            .unwrap()
            .starts_with("invalid items block: ")
    );

    let (status, body) = setup.done(id, "tickets").await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains("line 3:") && body.contains("extra"), "{body}");
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "waiting", "{detail:#}");
    let tickets = row(&detail, "tickets");
    assert_eq!(tickets["status"], "waiting");
    assert_eq!(tickets["waiting_for"], "user");
    assert_eq!(tickets["failure"], failure);
    assert!(tickets["taken_over_at"].is_string());
    assert_eq!(tickets["terminal"]["id"], terminal.as_str());
    assert_eq!(row(&detail, "implement")["status"], "pending");
    assert_eq!(row(&detail, "implement")["items"], Value::Null);

    let block = items_block(&[("t1", &[], "do t1 MARK2")]);
    setup.say_file(&terminal, "valid", &block, "MARK2").await;
    let (status, body) = setup.done(id, "tickets").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(item_ids(&detail, "implement"), ["t1"]);
    assert_eq!(deliverable(&detail, "tickets"), block.trim_end());
}

#[tokio::test]
async fn reopen_terminal_resumes_the_session_of_the_item_and_step_done_then_opens_the_next() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
        let id = setup
            .run_interactive_items(source, &block, "permissions: edits")
            .await;
        let exited = setup.exit_item_source(id, "t1", source).await;
        let session = item_session_id(&setup.detail(id).await, "implement", "t1");

        let (status, body) = setup.reopen_item(id, "implement", "t1").await;

        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let reopened = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        assert_ne!(reopened, exited, "{source}");
        let detail = setup.item_running_in(id, "t1", &reopened).await;
        assert_eq!(
            item_statuses(&detail, "implement"),
            ["waiting", "pending"],
            "{source}"
        );
        assert_eq!(
            item_session_id(&detail, "implement", "t1"),
            session,
            "{source}"
        );
        // The exited Terminal is closed: one remains, linked to the item.
        let (status, _) = setup.get(&format!("/api/terminals/{exited}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{source}");
        assert_eq!(setup.terminal_count().await, 1, "{source}");
        let terminal = setup.terminal(&reopened).await;
        assert_eq!(
            terminal["workflow"],
            item_link(id, &detail, "t1"),
            "{source}"
        );
        assert_eq!(terminal["current_session"], session.as_str(), "{source}");
        // The item's session resumed with the step's flags and no prompt.
        setup.type_line(&reopened, "args");
        let replies = setup.replies(source, &session, 2).await;
        assert_eq!(
            replies.last().unwrap(),
            &step_resume_flags(source, &session, "implement"),
            "{source}"
        );
        // A second reopen starts nothing.
        let (status, body) = setup.reopen_item(id, "implement", "t1").await;
        assert_eq!(status, StatusCode::OK, "{source}: {body}");
        assert_eq!(json_of(&body)["terminal_id"], reopened.as_str(), "{source}");

        // The reopened item is ended like any: the next item's Terminal opens.
        setup
            .say_and_end(id, "t1", &reopened, "the work of t1")
            .await;
        let detail = setup.waiting_on_item(id, "t2").await;
        assert_eq!(
            item_statuses(&detail, "implement"),
            ["done", "waiting"],
            "{source}"
        );
        // Reopen t2 once its Source exited.
        let current = item_terminal_id(&detail, "implement", "t2");
        setup.type_line(&current, "exit 0");
        setup
            .wait_for(id, "the Terminal of t2 to be exited", |detail| {
                item_row(detail, "implement", "t2")["terminal"]["state"] == "exited"
            })
            .await;
        let (status, body) = setup.reopen_item(id, "implement", "t2").await;
        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let again = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        let detail = setup.item_running_in(id, "t2", &again).await;
        assert_eq!(
            setup.terminal(&again).await["workflow"],
            item_link(id, &detail, "t2"),
            "{source}"
        );
        assert_ne!(
            item_session_id(&detail, "implement", "t2"),
            session,
            "{source}"
        );
        let (status, _) = setup
            .send("DELETE", &format!("/api/terminals/{again}"), None)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}");
        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
    }
}

#[tokio::test]
async fn takeover_of_a_failed_item_resumes_its_session_and_step_done_lets_the_remaining_items_run_on_their_own()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let marker = setup.reply_marker(
            "items",
            &items_block(&[
                ("t1", &[], "do t1"),
                ("t2", &[], "do t2 FAKE_EXIT_LATE"),
                ("t3", &["t2"], "do t3"),
            ]),
        );
        // `implement` fails on t2 after writing its session; the Workflow is
        // over, so the engine no longer holds it.
        let id = setup
            .run(&[
                step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
                step_with(
                    "implement",
                    source,
                    "do implement",
                    "for_each: tickets\npermissions: edits",
                ),
                step_with("review", "omp", "do review", "needs: [implement]"),
            ])
            .await;
        let failed = setup.finished(id).await;
        assert_eq!(failed["status"], "failed", "{source}: {failed:#}");
        let t2 = item_row(&failed, "implement", "t2");
        assert_eq!(t2["status"], "failed", "{source}");
        assert_eq!(t2["can_take_over"], true, "{source}");
        let session = item_session_id(&failed, "implement", "t2");

        let (status, body) = setup.takeover_item(id, "implement", "t2").await;

        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        let detail = setup.item_running_in(id, "t2", &terminal).await;
        // One write: the Workflow waits again, the item waits for the user,
        // taken over, its failure kept; the others are untouched.
        assert_eq!(detail["status"], "waiting", "{source}: {detail:#}");
        assert_eq!(detail["ended_at"], Value::Null, "{source}");
        assert_eq!(row(&detail, "implement")["status"], "waiting", "{source}");
        let item = item_row(&detail, "implement", "t2");
        assert_eq!(item["waiting_for"], "user", "{source}");
        assert_eq!(item["in_step_terminal"], true, "{source}");
        assert_eq!(item["can_take_over"], false, "{source}");
        assert_eq!(
            item_statuses(&detail, "implement"),
            ["done", "waiting", "pending"],
            "{source}"
        );
        assert!(item["taken_over_at"].is_string(), "{source}");
        assert_eq!(item["failure"], "exit code 3", "{source}");
        assert_eq!(item["ended_at"], Value::Null, "{source}");
        assert_eq!(item["session"]["session_id"], session.as_str(), "{source}");
        assert_eq!(
            item_row(&detail, "implement", "t1")["taken_over_at"],
            Value::Null,
            "{source}"
        );
        assert_eq!(row(&detail, "review")["status"], "pending", "{source}");
        assert_eq!(
            setup.terminal(&terminal).await["workflow"],
            item_link(id, &detail, "t2"),
            "{source}"
        );
        // The same session, never a fork, with the step's flags and no prompt.
        setup.type_line(&terminal, "args");
        let replies = setup.replies(source, &session, 2).await;
        assert_eq!(
            replies.last().unwrap(),
            &step_resume_flags(source, &session, "implement"),
            "{source}"
        );
        // Taken over once; the item awaits the user's words, not a gate.
        let (status, _) = setup.takeover_item(id, "implement", "t2").await;
        assert_eq!(status, StatusCode::CONFLICT, "{source}");
        let (status, _) = setup.approve_item(id, "implement", "t2").await;
        assert_eq!(status, StatusCode::CONFLICT, "{source}");

        // Step done ends t2; t3 then runs on its own, and the step is done.
        setup
            .say_and_end(id, "t2", &terminal, "the finished t2")
            .await;
        let detail = setup.finished(id).await;

        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        assert_eq!(
            item_statuses(&detail, "implement"),
            ["done", "done", "done"],
            "{source}"
        );
        assert_eq!(
            item_row(&detail, "implement", "t2")["deliverable"],
            "the finished t2",
            "{source}"
        );
        assert!(item_row(&detail, "implement", "t2")["ended_at"].is_string());
        let third = item_row(&detail, "implement", "t3");
        assert!(
            at(&third["started_at"]) >= at(&item_row(&detail, "implement", "t2")["ended_at"]),
            "{source}"
        );
        assert!(
            third["deliverable"]
                .as_str()
                .unwrap()
                .contains("## Item t3"),
            "{source}"
        );
        assert!(
            deliverable(&detail, "implement").contains("#### t2\n\nthe finished t2\n\n#### t3"),
            "{source}"
        );
        assert!(row(&detail, "review")["status"] == "done", "{source}");
        setup
            .wait_for(id, "the Terminal to be closed", |detail| {
                item_row(detail, "implement", "t3")["terminal"].is_null()
            })
            .await;
        assert_eq!(setup.terminal_count().await, 0, "{source}");
    }
}

#[tokio::test]
async fn after_a_clear_the_item_follows_the_new_session_and_step_done_reads_that_one() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let block = items_block(&[("t1", &[], "do t1")]);
        let id = setup.run_interactive_items(source, &block, "").await;
        let detail = setup.waiting_on_item(id, "t1").await;
        let terminal = item_terminal_id(&detail, "implement", "t1");
        let first = item_session_id(&detail, "implement", "t1");
        setup.replies(source, &first, 1).await;
        let mut events = setup.events().await;

        setup.type_line(&terminal, "session");

        let change = json!({ "workflow_id": id, "project_id": setup.project_id });
        assert_eq!(next_workflow_change(&mut events).await, change, "{source}");
        let detail = setup
            .wait_for(id, "the item to follow the new session", |detail| {
                maybe_item(detail, "implement", "t1")["session"]["session_id"]
                    .as_str()
                    .is_some_and(|session| session != first)
            })
            .await;
        let second = item_session_id(&detail, "implement", "t1");
        assert_eq!(
            item_row(&detail, "implement", "t1")["session"]["session_id"],
            second.as_str(),
            "{source}"
        );
        assert_eq!(
            item_row(&detail, "implement", "t1")["earlier_sessions"],
            json!([]),
            "{source}"
        );
        setup.replies(source, &second, 1).await;

        let (status, body) = setup.done_item(id, "implement", "t1").await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let detail = setup.finished(id).await;
        assert_eq!(
            item_row(&detail, "implement", "t1")["deliverable"],
            format!("new session {second}"),
            "{source}"
        );
        // Only the new session is linked to the item.
        let (_, old) = setup.get(&format!("/api/sessions/{source}/{first}")).await;
        assert_eq!(old["workflow"], Value::Null, "{source}");
        let (_, new) = setup.get(&format!("/api/sessions/{source}/{second}")).await;
        assert_eq!(new["workflow"], item_link(id, &detail, "t1"), "{source}");
    }
}

#[tokio::test]
async fn resuming_the_current_session_of_an_item_waiting_for_the_user_answers_409_naming_the_item()
{
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
        let id = setup.run_interactive_items(source, &block, "").await;
        let detail = setup.waiting_on_item(id, "t1").await;
        let terminal = item_terminal_id(&detail, "implement", "t1");
        let session = item_session_id(&detail, "implement", "t1");
        setup.replies(source, &session, 1).await;

        let (status, body) = setup.resume_session(source, &session).await;

        assert_eq!(status, StatusCode::CONFLICT, "{source}: {body}");
        assert!(
            body.contains("item \"t1\" of step \"implement\""),
            "{source}: {body}"
        );
        // Nothing started: the one Terminal is the item's.
        assert_eq!(setup.terminal_count().await, 1, "{source}");
        assert!(!setup.is_launched(source, &session).await, "{source}");

        // Once the item is ended, its session resumes as a Launched session.
        setup
            .say_and_end(id, "t1", &terminal, "the work of t1")
            .await;
        setup.waiting_on_item(id, "t2").await;
        let (status, body) = setup.resume_session(source, &session).await;
        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        assert!(setup.is_launched(source, &session).await, "{source}");

        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
    }
}

#[tokio::test]
async fn stop_closes_the_terminal_of_the_item_and_marks_it_and_the_step_stopped() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    let id = setup.run_interactive_items("claude-code", &block, "").await;
    setup.waiting_on_item(id, "t1").await;
    let pids = setup.hanging(1).await;

    let (status, body) = setup.stop(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // The Source is gone when the answer comes.
    assert!(pids.iter().all(|pid| !is_alive(*pid)), "{pids:?}");
    assert_eq!(setup.terminal_count().await, 0);
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "stopped", "{detail:#}");
    assert_eq!(item_statuses(&detail, "implement"), ["stopped", "pending"]);
    let step = row(&detail, "implement");
    assert_eq!(step["status"], "stopped");
    assert_eq!(
        item_row(&detail, "implement", "t1")["terminal"],
        Value::Null
    );
    assert!(at(&item_row(&detail, "implement", "t1")["ended_at"]).timestamp() > 0);
    assert_eq!(row(&detail, "review")["status"], "pending");
}

#[tokio::test]
async fn the_engines_shutdown_closes_the_terminal_of_the_item_and_stops_the_workflow() {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    let id = setup.run_interactive_items("omp", &block, "").await;
    setup.waiting_on_item(id, "t1").await;
    let pids = setup.hanging(1).await;

    setup.workflows.shutdown().await;

    assert!(pids.iter().all(|pid| !is_alive(*pid)), "{pids:?}");
    assert_eq!(setup.terminal_count().await, 0);
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "stopped", "{detail:#}");
    assert_eq!(detail["stop_reason"], "serve");
    assert_eq!(item_statuses(&detail, "implement"), ["stopped", "pending"]);
    assert_eq!(
        item_row(&detail, "implement", "t1")["terminal"],
        Value::Null
    );
}

#[tokio::test]
async fn an_interactive_item_whose_terminal_cannot_start_fails_the_item_and_leaves_its_dependant_pending()
 {
    // Claude Code is missing, oh-my-pi is faked.
    let setup = Setup::with_fakes(false, true).await;
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &["t1"], "do t2")]);
    let id = setup.run_interactive_items("claude-code", &block, "").await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert_eq!(item_statuses(&detail, "implement"), ["failed", "pending"]);
    let step = row(&detail, "implement");
    assert_eq!(step["status"], "failed");
    let failure = item_row(&detail, "implement", "t1")["failure"]
        .as_str()
        .unwrap();
    assert!(
        failure.contains(MISSING_PROGRAM) && failure.contains("not found"),
        "{failure}"
    );
    assert_eq!(
        item_row(&detail, "implement", "t1")["terminal"],
        Value::Null
    );
    assert_eq!(item_row(&detail, "implement", "t2")["session"], Value::Null);
    assert_eq!(row(&detail, "review")["status"], "pending");
    assert_eq!(setup.terminal_count().await, 0);
}

// --- Retry (ticket #131, spec #123): a failed step or item runs again in a new session.

impl Setup {
    /// `POST /api/workflows/{id}/steps/{step}/retry`.
    async fn retry(&self, id: i64, step: &str) -> (StatusCode, String) {
        self.send(
            "POST",
            &format!("/api/workflows/{id}/steps/{step}/retry"),
            None,
        )
        .await
    }

    /// A marker that makes a fake fail, once its session is written, until
    /// the returned file exists, and that file: a test creates it before
    /// the Retry that must succeed where the first run failed.
    fn fail_until(&self, name: &str) -> (String, PathBuf) {
        let dir = self.repo.parent().unwrap().join("gates");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        (format!("FAKE_FAIL_UNTIL={}", path.display()), path)
    }

    /// Puts the interactive oh-my-pi fake back where a test removed it.
    fn restore_omp_tui(&self) {
        let root = std::fs::canonicalize(self.db_path.parent().unwrap()).unwrap();
        let home = root.join("home");
        write_fake(
            &root.join("bin"),
            "omp-tui",
            "fake-omp-tui.sh",
            (
                &home.join(".omp/agent/sessions"),
                &home.join(".omp/agent/terminal-sessions"),
                &root.join("pids"),
            ),
        );
    }
}

/// The earlier sessions of a row, as `(session id, replaced_by, failure)`.
fn earlier_of(row: &Value) -> Vec<(String, String, Option<String>)> {
    row["earlier_sessions"]
        .as_array()
        .unwrap_or_else(|| panic!("no earlier sessions in {row:#}"))
        .iter()
        .map(|earlier| {
            (
                earlier["session"]["session_id"]
                    .as_str()
                    .unwrap()
                    .to_string(),
                earlier["replaced_by"].as_str().unwrap().to_string(),
                earlier["failure"].as_str().map(str::to_string),
            )
        })
        .collect()
}

#[tokio::test]
async fn retry_of_a_failed_step_runs_it_again_in_a_new_session_keeps_the_failed_one_and_revives_the_workflow()
 {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let (marker, release) = setup.fail_until("draft");
        // `draft` writes its session then exits non-zero until released; its
        // Workflow is over (`last` can never start), so the engine no longer
        // holds it.
        let id = setup
            .run(&[
                step_with(
                    "draft",
                    source,
                    &format!("{marker} FAKE_SLEEP Write."),
                    // OpenCode has no `edits` permissions.
                    if source == "opencode" {
                        ""
                    } else {
                        "permissions: edits"
                    },
                ),
                step_with("last", "omp", "Finish.", "needs: [draft]"),
            ])
            .await;
        let failed = setup.finished(id).await;
        assert_eq!(failed["status"], "failed", "{source}: {failed:#}");
        assert!(failed["ended_at"].is_string(), "{source}");
        let draft = row(&failed, "draft");
        assert_eq!(draft["failure"], "exit code 3", "{source}");
        assert_eq!(draft["can_retry"], true, "{source}");
        assert_eq!(row(&failed, "last")["can_retry"], false, "{source}");
        let first = session_id(&failed, "draft");
        std::fs::write(&release, "").unwrap();
        let mut events = setup.events().await;

        let (status, body) = setup.retry(id, "draft").await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        assert_eq!(
            next_workflow_change(&mut events).await,
            json!({ "workflow_id": id, "project_id": setup.project_id }),
            "{source}"
        );
        // One write: the Workflow is running again with no end date, the step
        // is cleared of its failure and end date, the failed session is an
        // earlier one (with its failure).
        let running = setup
            .wait_for(id, "draft to run again", |detail| {
                row(detail, "draft")["status"] == "running"
            })
            .await;
        assert_eq!(running["status"], "running", "{source}: {running:#}");
        assert_eq!(running["ended_at"], Value::Null, "{source}");
        let draft = row(&running, "draft");
        assert_eq!(draft["failure"], Value::Null, "{source}");
        assert_eq!(draft["ended_at"], Value::Null, "{source}");
        assert_eq!(draft["can_retry"], false, "{source}");
        assert_eq!(
            earlier_of(draft),
            [(
                first.clone(),
                "retry".to_string(),
                Some("exit code 3".to_string())
            )],
            "{source}"
        );

        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        assert!(detail["ended_at"].is_string(), "{source}");
        let draft = row(&detail, "draft");
        let second = session_id(&detail, "draft");
        assert_ne!(second, first, "{source}");
        assert_eq!(draft["status"], "done", "{source}");
        assert_eq!(draft["failure"], Value::Null, "{source}");
        let earlier = &draft["earlier_sessions"][0];
        assert_eq!(
            earlier["session"],
            json!({ "source": source, "session_id": first }),
            "{source}"
        );
        assert!(
            at(&earlier["replaced_at"]) >= at(&earlier["started_at"]),
            "{source}"
        );
        // A new session built from the step's prompt, never a resume.
        let text = deliverable(&detail, "draft");
        assert!(text.contains("\n\nFAKE_FAIL_UNTIL="), "{source}: {text}");
        assert!(text.contains("Write."), "{source}: {text}");
        assert!(!text.contains("--resume"), "{source}: {text}");
        // The new session is the one encordia chose, for the Sources that
        // take an id.
        let session_flag = match source {
            "claude-code" => Some(format!("--session-id {second}")),
            "opencode" => Some(format!("--session {second}")),
            _ => None,
        };
        if let Some(flag) = session_flag {
            assert!(text.contains(&flag), "{source}: {text}");
        }
        assert!(
            deliverable(&detail, "last").contains("### draft"),
            "{source}"
        );
    }
}

#[tokio::test]
async fn retry_whose_program_has_gone_fails_the_step_again_with_the_reason_and_ends_the_workflow_again()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("draft", "omp", "FAKE_EXIT_LATE Write.", ""),
            step_with("last", "omp", "Finish.", "needs: [draft]"),
        ])
        .await;
    let failed = setup.finished(id).await;
    let first = session_id(&failed, "draft");
    std::fs::remove_file(setup.db_path.parent().unwrap().join("bin/omp")).unwrap();

    let (status, body) = setup.retry(id, "draft").await;

    // As at launch: the step fails again with the reason, it does not 422.
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup
        .wait_for(id, "draft to fail again", |detail| {
            row(detail, "draft")["failure"]
                .as_str()
                .is_some_and(|failure| failure.contains("not found"))
        })
        .await;
    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert!(detail["ended_at"].is_string(), "{detail:#}");
    assert!(at(&detail["ended_at"]) >= at(&failed["ended_at"]));
    let draft = row(&detail, "draft");
    assert_eq!(draft["status"], "failed");
    assert_eq!(draft["session"], Value::Null);
    assert!(draft["ended_at"].is_string());
    assert_eq!(draft["can_retry"], true);
    assert_eq!(
        earlier_of(draft),
        [(first, "retry".to_string(), Some("exit code 3".to_string()))]
    );
    assert_eq!(row(&detail, "last")["status"], "pending");
}

#[tokio::test]
async fn retry_of_an_interactive_step_whose_terminal_could_not_start_opens_it_and_the_workflow_waits()
 {
    let setup = Setup::faked().await;
    std::fs::remove_file(setup.db_path.parent().unwrap().join("bin/omp-tui")).unwrap();
    let id = setup
        .run(&[
            tui_step("talk", "omp", "Talk it over.", ""),
            step_with("after", "omp", "do after", "needs: [talk]"),
        ])
        .await;
    let failed = setup.finished(id).await;
    let talk = row(&failed, "talk");
    assert_eq!(talk["status"], "failed", "{failed:#}");
    assert!(talk["failure"].as_str().unwrap().contains("not found"));
    assert_eq!(talk["can_retry"], true);
    setup.restore_omp_tui();

    let (status, body) = setup.retry(id, "talk").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.waiting_with_terminal(id, "talk").await;
    assert_eq!(detail["status"], "waiting", "{detail:#}");
    assert_eq!(detail["ended_at"], Value::Null);
    let talk = row(&detail, "talk");
    assert_eq!(talk["waiting_for"], "user");
    assert_eq!(talk["failure"], Value::Null);
    assert_eq!(talk["ended_at"], Value::Null);
    assert_eq!(talk["terminal"]["state"], "running");
    // The failed run had no session: nothing became an earlier session.
    assert_eq!(earlier_of(talk), []);
    // The Terminal runs the step's prompt, and ending it starts `after`.
    let terminal = terminal_id(&detail, "talk");
    setup.type_line(&terminal, "reply_marked the talk is over");
    setup.session_file_holds("the talk is over").await;
    let (status, body) = setup.done(id, "talk").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
}

#[tokio::test]
async fn retry_of_a_failed_item_runs_it_again_in_a_new_session_keeps_the_done_items_and_goes_on_with_the_next()
 {
    let setup = Setup::faked().await;
    let (marker, release) = setup.fail_until("t2");
    let block = items_block(&[
        ("t1", &[], "do t1"),
        ("t2", &[], &format!("do t2 {marker}")),
        ("t3", &["t2"], "do t3"),
    ]);
    let id = setup.run_items(&block, "").await;
    let failed = setup.finished(id).await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    assert_eq!(
        item_statuses(&failed, "implement"),
        ["done", "failed", "pending"]
    );
    assert_eq!(item_row(&failed, "implement", "t2")["can_retry"], true);
    assert_eq!(row(&failed, "implement")["can_retry"], false);
    let done_before = item_row(&failed, "implement", "t1").clone();
    let first = item_row(&failed, "implement", "t2")["session"]["session_id"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::write(&release, "").unwrap();

    let (status, body) = setup.retry_item(id, "implement", "t2").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "done", "done"]
    );
    // The done item is untouched: same session, deliverable and dates.
    assert_eq!(item_row(&detail, "implement", "t1"), &done_before);
    let retried = item_row(&detail, "implement", "t2");
    let second = retried["session"]["session_id"].as_str().unwrap();
    assert_ne!(second, first);
    assert_eq!(retried["failure"], Value::Null);
    assert_eq!(
        earlier_of(retried),
        [(first, "retry".to_string(), Some("exit code 3".to_string()))]
    );
    assert!(retried["deliverable"].as_str().unwrap().contains("do t2"));
    assert_eq!(earlier_of(item_row(&detail, "implement", "t3")), []);
    // The step itself holds no earlier session: its items do.
    assert_eq!(earlier_of(row(&detail, "implement")), []);
    assert_eq!(row(&detail, "implement")["failure"], Value::Null);
    let review = deliverable(&detail, "review");
    for item in ["t1", "t2", "t3"] {
        assert!(review.contains(&format!("#### {item}")), "{review}");
    }
}

#[tokio::test]
async fn retry_works_while_another_branch_still_runs_and_the_workflow_never_ends_meanwhile() {
    let setup = Setup::faked().await;
    let (marker, release) = setup.fail_until("draft");
    // `hang` keeps the Workflow in progress, so the engine holds it.
    let id = setup
        .run(&[
            step_with("draft", "omp", &format!("{marker} Write."), ""),
            step_with("hang", "omp", "do it FAKE_HANG", ""),
            step_with("last", "omp", "Finish.", "needs: [draft]"),
        ])
        .await;
    let detail = setup
        .wait_for(id, "draft to fail and hang to run", |detail| {
            row(detail, "draft")["status"] == "failed" && row(detail, "hang")["status"] == "running"
        })
        .await;
    assert_eq!(detail["ended_at"], Value::Null);
    std::fs::write(&release, "").unwrap();

    let (status, body) = setup.retry(id, "draft").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup
        .wait_for(id, "draft and last to finish", |detail| {
            row(detail, "last")["status"] == "done"
        })
        .await;
    assert_eq!(row(&detail, "draft")["status"], "done", "{detail:#}");
    assert_eq!(row(&detail, "hang")["status"], "running");
    assert_eq!(detail["status"], "running");
    assert_eq!(detail["ended_at"], Value::Null);
    assert_eq!(earlier_of(row(&detail, "draft")).len(), 1);
    // The other branch was not touched: Stop still kills it.
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.stopped(id).await;
    assert_eq!(row(&detail, "hang")["status"], "stopped");
}

#[tokio::test]
async fn the_earlier_session_of_a_retried_step_resumes_while_the_new_one_runs() {
    let setup = Setup::faked().await;
    let (fail_marker, release_fail) = setup.fail_until("draft-fails");
    let (hang_marker, release_hang) = setup.wait_until("draft-hangs");
    // The first run does not hang (its file exists) and fails; the Retry
    // hangs (the file is gone) and does not fail.
    std::fs::write(&release_hang, "").unwrap();
    let id = setup
        .run(&[step_with(
            "draft",
            "omp",
            &format!("{fail_marker} {hang_marker} Write."),
            "",
        )])
        .await;
    let failed = setup.finished(id).await;
    assert_eq!(row(&failed, "draft")["status"], "failed", "{failed:#}");
    let earlier = session_id(&failed, "draft");
    std::fs::remove_file(&release_hang).unwrap();
    std::fs::write(&release_fail, "").unwrap();
    let (status, body) = setup.retry(id, "draft").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup
        .wait_for(id, "the retried draft to run in a new session", |detail| {
            row(detail, "draft")["status"] == "running"
                && session_id_of(detail, "draft").is_some_and(|session| session != earlier)
        })
        .await;
    let current = session_id(&detail, "draft");

    // The current session is written by the running process: refused.
    let (status, body) = setup.resume_session("omp", &current).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // The earlier one is no step's any more: it resumes.
    setup.session_archived("omp", &earlier).await;
    let (status, body) = setup.resume_session("omp", &earlier).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[tokio::test]
async fn retry_of_a_step_whose_refusal_failed_drops_its_refused_deliverable_while_it_runs_again() {
    let setup = Setup::faked().await;
    // The first run does not hang (its file exists); the Retry hangs until
    // the test looks at it.
    let (hang_marker, release) = setup.wait_until("draft");
    std::fs::write(&release, "").unwrap();
    let id = setup
        .run(&[step_with(
            "draft",
            "omp",
            &format!("{hang_marker} Write."),
            "gate: true",
        )])
        .await;
    setup.waiting(id, "draft").await;
    let (status, body) = setup.refuse(id, "draft", "FAKE_EXIT_3 redo").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let failed = setup.finished(id).await;
    assert_eq!(row(&failed, "draft")["status"], "failed", "{failed:#}");
    // The refused deliverable is still the step's.
    assert!(row(&failed, "draft")["deliverable"].is_string());
    std::fs::remove_file(&release).unwrap();

    let (status, body) = setup.retry(id, "draft").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let running = setup
        .wait_for(id, "draft to run again", |detail| {
            row(detail, "draft")["status"] == "running"
        })
        .await;
    assert_eq!(row(&running, "draft")["deliverable"], Value::Null);
    std::fs::write(&release, "").unwrap();
    let detail = setup
        .wait_for(id, "the gate of the new run", |detail| {
            row(detail, "draft")["waiting_for"] == "gate"
        })
        .await;
    assert!(deliverable(&detail, "draft").contains("Write."));
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[tokio::test]
async fn retry_answers_409_when_the_step_is_not_failed_or_the_workflow_is_stopped_and_changes_nothing()
 {
    let setup = Setup::faked().await;
    let done = setup.run(&[step_with("only", "omp", "do it", "")]).await;
    let pending = setup
        .run(&[
            step_with("first", "omp", "FAKE_EXIT_3 do it", ""),
            step_with("second", "omp", "do it", "needs: [first]"),
        ])
        .await;
    let gate = setup
        .run(&[step_with("draft", "omp", "Write.", "gate: true")])
        .await;
    let interactive = setup.run(&[tui_step("talk", "omp", "Talk.", "")]).await;
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    let gated_items = setup.run_items_with(&block, "", "gate: true").await;
    let running_and_failed = setup
        .run(&[
            step_with("hang", "omp", "do it FAKE_HANG", ""),
            step_with("late", "omp", "FAKE_EXIT_LATE do it", ""),
        ])
        .await;
    let stopped = setup
        .run(&[
            step_with("hang", "omp", "do it FAKE_HANG", ""),
            step_with("late", "omp", "FAKE_EXIT_LATE do it", ""),
        ])
        .await;
    for id in [done, pending] {
        setup.finished(id).await;
    }
    setup.waiting(gate, "draft").await;
    setup.waiting_with_terminal(interactive, "talk").await;
    setup.waiting(gated_items, "implement").await;
    for id in [running_and_failed, stopped] {
        setup
            .wait_for(id, "hang to run and late to fail", |detail| {
                row(detail, "hang")["status"] == "running"
                    && row(detail, "late")["status"] == "failed"
            })
            .await;
    }
    let (status, body) = setup.stop(stopped).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let stopped_detail = setup.stopped(stopped).await;
    // The pure rule: only a failed step of a Workflow with no stop reason.
    assert_eq!(row(&stopped_detail, "late")["can_retry"], false);
    let running_detail = setup.detail(running_and_failed).await;
    assert_eq!(row(&running_detail, "late")["can_retry"], true);
    assert_eq!(row(&running_detail, "hang")["can_retry"], false);

    let cases = [
        (done, "only", "done"),
        (pending, "second", "pending"),
        (gate, "draft", "waiting"),
        (interactive, "talk", "waiting"),
        (running_and_failed, "hang", "running"),
        (stopped, "late", "resume the workflow first"),
    ];
    let terminals_before = setup.terminal_count().await;
    for (id, step, reason) in cases {
        let before = setup.detail(id).await;

        let (status, body) = setup.retry(id, step).await;

        assert_eq!(status, StatusCode::CONFLICT, "{step} of {id}: {body}");
        assert!(body.contains(reason), "{step} of {id}: {body}");
        assert_eq!(setup.detail(id).await, before, "{step} of {id}");
        assert_eq!(setup.terminal_count().await, terminals_before, "{step}");
    }

    // An item that is not failed: its own status is what the answer names.
    let before = setup.detail(gated_items).await;
    let (status, body) = setup.retry_item(gated_items, "implement", "t1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains("waiting"), "{body}");
    assert_eq!(setup.detail(gated_items).await, before);
}

#[tokio::test]
async fn retry_answers_422_for_a_directory_or_a_skill_that_is_gone_and_changes_nothing() {
    let setup = Setup::faked().await;
    setup.write_skill("grilling");
    setup.write_skill("review");
    let (marker, release) = setup.fail_until("draft");
    // `spec` is done, `draft` fails, `last` is pending.
    let id = setup
        .run(&[
            step_with("spec", "omp", "Write.", "skills: [grilling]"),
            step_with(
                "draft",
                "omp",
                &format!("{marker} Write."),
                "needs: [spec]\nskills: [tdd]",
            ),
            step_with("last", "omp", "Finish.", "needs: [draft]\nskills: [review]"),
        ])
        .await;
    let failed = setup.finished(id).await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    std::fs::write(&release, "").unwrap();
    let skills = setup.repo.join(".agents/skills");

    // The directory first.
    let hidden = setup.repo.with_file_name("repo-away");
    std::fs::rename(&setup.repo, &hidden).unwrap();
    let (status, body) = setup.retry(id, "draft").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("does not exist"), "{body}");
    std::fs::rename(&hidden, &setup.repo).unwrap();
    assert_eq!(setup.detail(id).await, failed);

    // A skill of a pending step is gone: `last` could not start.
    std::fs::remove_dir_all(skills.join("review")).unwrap();
    let (status, body) = setup.retry(id, "draft").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("review"), "{body}");
    assert_eq!(setup.detail(id).await, failed);

    // A skill of the retried step is gone: its new session needs it.
    setup.write_skill("review");
    std::fs::remove_dir_all(skills.join("tdd")).unwrap();
    let (status, body) = setup.retry(id, "draft").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("draft") && body.contains("tdd"), "{body}");
    assert_eq!(setup.detail(id).await, failed);

    // The skill of a done step is never needed again.
    setup.write_skill("tdd");
    std::fs::remove_dir_all(skills.join("grilling")).unwrap();
    let (status, body) = setup.retry(id, "draft").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    // The pending step started with the skill resolved at the Retry.
    let last = deliverable(&detail, "last");
    assert!(last.contains("`.agents/skills/review/SKILL.md`"), "{last}");
}

#[tokio::test]
async fn retry_answers_422_naming_a_source_serve_does_not_index_and_changes_nothing() {
    // A Workflow an earlier `serve` ran on both Sources, failed; this one
    // indexes oh-my-pi only.
    let seed = |conn: &mut rusqlite::Connection, project_id: i64, failed_source: &str| {
        use encordia_core::execution::StepStatus;
        let steps = [
            step_with("draft", failed_source, "do draft", ""),
            step_with("last", "claude-code", "do last", "needs: [draft]"),
        ];
        let now = "2026-09-20T09:00:00Z".parse().unwrap();
        let id = archive::create_workflow(
            conn,
            &archive::NewWorkflow {
                includes: Default::default(),
                project_id,
                template_name: "flow".to_string(),
                template_text: template_of(&steps),
                name: failed_source.to_string(),
                cwd: "/tmp".to_string(),
                workflow_inputs: Default::default(),
                start: None,
                steps: [(failed_source, "draft"), ("claude-code", "last")]
                    .iter()
                    .map(|(source, step_id)| archive::NewWorkflowStep {
                        step_id: step_id.to_string(),
                        source: source.to_string(),
                        input: None,
                    })
                    .collect(),
            },
            now,
        )
        .unwrap();
        archive::update_workflow_step(
            conn,
            &archive::StepUpdate {
                workflow_id: id,
                step_id: "draft".to_string(),
                status: StepStatus::Failed,
                session_id: None,
                deliverable: None,
                failure: Some("exit code 3".to_string()),
                workflow_ends: true,
                taken_over: false,
                retried: false,
                item: None,
                diff: archive::DiffUpdate::default(),
                freeze: Vec::new(),
                state: None,
                clears_warning: false,
            },
            now,
        )
        .unwrap();
        id
    };
    let mut ids = Vec::new();
    let setup = Setup::start((true, true, true), &[Source::Omp], |conn, project_id| {
        ids.push(seed(conn, project_id, "omp"));
        ids.push(seed(conn, project_id, "claude-code"));
        ids.push(seed(conn, project_id, "opencode"));
    })
    .await;
    let [pending_source, retried_source, opencode_source] = ids[..] else {
        panic!("three Workflows were seeded");
    };

    for (id, named) in [
        (pending_source, "claude-code (steps last)"),
        (retried_source, "claude-code (steps draft, last)"),
        (opencode_source, "opencode (steps draft)"),
    ] {
        let before = setup.detail(id).await;

        let (status, body) = setup.retry(id, "draft").await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(body.contains(named), "{body}");
        assert_eq!(setup.detail(id).await, before);
    }
}

#[tokio::test]
async fn retry_answers_404_for_an_unknown_workflow_step_or_malformed_id() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("only", "omp", "FAKE_EXIT_LATE do it", "")])
        .await;
    setup.finished(id).await;

    for (workflow, step) in [("9999", "only"), ("abc", "only"), ("-1", "only")] {
        let (status, body) = setup
            .send(
                "POST",
                &format!("/api/workflows/{workflow}/steps/{step}/retry"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{workflow}: {body}");
    }
    let (status, body) = setup.retry(id, "nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

// --- Resume (ticket #132, spec #123): a stopped Workflow goes back in progress.

impl Setup {
    /// `POST /api/workflows/{id}/resume`.
    async fn resume(&self, id: i64) -> (StatusCode, String) {
        self.send("POST", &format!("/api/workflows/{id}/resume"), None)
            .await
    }
}

#[tokio::test]
async fn resume_of_a_step_stopped_while_waiting_for_its_gate_waits_for_it_again_with_its_deliverable()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with("draft", source, "Write.", "gate: true"),
                step_with("last", "omp", "Finish.", "needs: [draft]"),
            ])
            .await;
        let waiting = setup.waiting(id, "draft").await;
        let session = session_id(&waiting, "draft");
        let text = deliverable(&waiting, "draft");
        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let stopped = setup.detail(id).await;
        assert_eq!(stopped["status"], "stopped", "{source}");
        assert_eq!(row(&stopped, "draft")["status"], "stopped", "{source}");

        let (status, body) = setup.resume(id).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let resumed = setup.detail(id).await;
        assert_eq!(resumed["status"], "waiting", "{source}: {resumed:#}");
        assert_eq!(resumed["stop_reason"], Value::Null, "{source}");
        assert_eq!(resumed["ended_at"], Value::Null, "{source}");
        let draft = row(&resumed, "draft");
        assert_eq!(draft["status"], "waiting", "{source}");
        assert_eq!(draft["waiting_for"], "gate", "{source}");
        assert_eq!(draft["ended_at"], Value::Null, "{source}");
        // Nothing ran again: the same session, the same deliverable.
        assert_eq!(session_id(&resumed, "draft"), session, "{source}");
        assert_eq!(deliverable(&resumed, "draft"), text, "{source}");
        assert!(earlier_of(draft).is_empty(), "{source}");
        assert_eq!(row(&resumed, "last")["status"], "pending", "{source}");

        // The gate works as before the stop.
        let (status, body) = setup.approve(id, "draft").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let done = setup.finished(id).await;
        assert_eq!(done["status"], "done", "{source}: {done:#}");
        assert!(deliverable(&done, "last").contains(&text), "{source}");
    }
}

impl Setup {
    /// A marker that makes a fake hang, once its session is named, until
    /// the returned file exists, and that file: a test creates it before
    /// the Resume that must finish a run the Stop killed.
    fn wait_until(&self, name: &str) -> (String, PathBuf) {
        let dir = self.repo.parent().unwrap().join("gates");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        (format!("FAKE_WAIT_UNTIL={}", path.display()), path)
    }
}

#[tokio::test]
async fn resume_of_a_step_the_stop_killed_runs_it_again_in_a_new_session_and_keeps_the_killed_one_as_an_earlier_session()
 {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let (marker, release) = setup.wait_until("work");
        let id = setup
            .run(&[
                step_with(
                    "work",
                    source,
                    &format!("{marker} Do it."),
                    // OpenCode has no `edits` permissions.
                    if source == "opencode" {
                        ""
                    } else {
                        "permissions: edits"
                    },
                ),
                step_with("after", "omp", "Finish.", "needs: [work]"),
            ])
            .await;
        let pids = setup.hanging(1).await;
        let running = setup
            .wait_for(id, "work to run with its session", |detail| {
                row(detail, "work")["status"] == "running"
                    && row(detail, "work")["session"].is_object()
            })
            .await;
        let killed = session_id(&running, "work");
        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        assert!(pids.iter().all(|pid| !is_alive(*pid)), "{source}");
        // The run the Resume starts is released.
        std::fs::write(&release, "").unwrap();
        let mut events = setup.events().await;

        let (status, body) = setup.resume(id).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        assert_eq!(
            next_workflow_change(&mut events).await,
            json!({ "workflow_id": id, "project_id": setup.project_id }),
            "{source}"
        );
        // One write: the Workflow runs again, the step too, with no end date
        // and no failure; the killed session is an earlier one.
        let resumed = setup.detail(id).await;
        assert_eq!(resumed["status"], "running", "{source}: {resumed:#}");
        assert_eq!(resumed["stop_reason"], Value::Null, "{source}");
        assert_eq!(resumed["ended_at"], Value::Null, "{source}");
        let work = row(&resumed, "work");
        assert_eq!(work["status"], "running", "{source}");
        assert_eq!(work["ended_at"], Value::Null, "{source}");
        assert_eq!(work["failure"], Value::Null, "{source}");
        assert_eq!(
            earlier_of(work),
            [(killed.clone(), "resume".to_string(), None)],
            "{source}"
        );
        assert_eq!(row(&resumed, "after")["status"], "pending", "{source}");

        let done = setup.finished(id).await;
        assert_eq!(done["status"], "done", "{source}: {done:#}");
        let second = session_id(&done, "work");
        assert_ne!(second, killed, "{source}");
        // A new session built from the step's prompt, never a resume.
        let text = deliverable(&done, "work");
        assert!(text.contains("Do it."), "{source}: {text}");
        assert!(!text.contains("--resume"), "{source}: {text}");
        let session_flag = match source {
            "claude-code" => Some(format!("--session-id {second}")),
            "opencode" => Some(format!("--session {second}")),
            _ => None,
        };
        if let Some(flag) = session_flag {
            assert!(text.contains(&flag), "{source}: {text}");
        }
        assert_eq!(
            earlier_of(row(&done, "work")),
            [(killed, "resume".to_string(), None)],
            "{source}"
        );
        assert!(deliverable(&done, "after").contains("### work"), "{source}");
    }
}

#[tokio::test]
async fn resume_of_an_interactive_step_reopens_its_terminal_on_its_session_and_step_done_ends_it() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                tui_step("talk", source, "Talk it over.", "permissions: edits"),
                step_with("last", "omp", "Finish.", "needs: [talk]"),
            ])
            .await;
        let detail = setup.waiting_with_terminal(id, "talk").await;
        let session = session_id(&detail, "talk");
        let first = terminal_id(&detail, "talk");
        // The Source wrote its session, as a resume needs it.
        setup.replies(source, &session, 1).await;
        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let stopped = setup.detail(id).await;
        assert_eq!(row(&stopped, "talk")["status"], "stopped", "{source}");
        assert_eq!(row(&stopped, "talk")["terminal"], Value::Null, "{source}");

        let (status, body) = setup.resume(id).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let resumed = setup
            .wait_for(id, "the Terminal to be reopened", |detail| {
                row(detail, "talk")["terminal"]["state"] == "running"
            })
            .await;
        assert_eq!(resumed["status"], "waiting", "{source}: {resumed:#}");
        assert_eq!(resumed["stop_reason"], Value::Null, "{source}");
        assert_eq!(resumed["ended_at"], Value::Null, "{source}");
        let talk = row(&resumed, "talk");
        assert_eq!(talk["status"], "waiting", "{source}");
        assert_eq!(talk["waiting_for"], "user", "{source}");
        assert_eq!(talk["ended_at"], Value::Null, "{source}");
        assert_eq!(session_id(&resumed, "talk"), session, "{source}");
        assert!(earlier_of(talk).is_empty(), "{source}");
        let reopened = terminal_id(&resumed, "talk");
        assert_ne!(reopened, first, "{source}");
        assert_eq!(setup.terminal_count().await, 1, "{source}");
        // The session resumed with the step's flags and no prompt (the fake
        // refuses a resume that has one).
        setup.type_line(&reopened, "args");
        let replies = setup.replies(source, &session, 2).await;
        assert_eq!(
            replies.last().unwrap(),
            &resume_flags(source, &session),
            "{source}"
        );

        setup.type_line(&reopened, "reply_marked the talk is over");
        setup.session_file_holds("the talk is over").await;
        let (status, body) = setup.done(id, "talk").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let done = setup.finished(id).await;
        assert_eq!(done["status"], "done", "{source}: {done:#}");
        assert_eq!(deliverable(&done, "talk"), "the talk is over", "{source}");
    }
}

#[tokio::test]
async fn resume_of_a_taken_over_step_reopens_its_terminal_and_keeps_its_takeover_and_failure() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with(
                    "draft",
                    source,
                    "FAKE_EXIT_LATE Write.",
                    "permissions: edits",
                ),
                step_with("last", "omp", "Finish.", "needs: [draft]"),
            ])
            .await;
        let failed = setup.finished(id).await;
        let session = session_id(&failed, "draft");
        let (status, body) = setup.takeover(id, "draft").await;
        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let first = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        setup.running_in(id, "draft", &first).await;
        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");

        let (status, body) = setup.resume(id).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let resumed = setup
            .wait_for(id, "the Terminal to be reopened", |detail| {
                let terminal = &row(detail, "draft")["terminal"];
                terminal["state"] == "running" && terminal["id"] != first.as_str()
            })
            .await;
        assert_eq!(resumed["status"], "waiting", "{source}: {resumed:#}");
        assert_eq!(resumed["ended_at"], Value::Null, "{source}");
        let draft = row(&resumed, "draft");
        assert_eq!(draft["status"], "waiting", "{source}");
        assert_eq!(draft["waiting_for"], "user", "{source}");
        assert_eq!(draft["can_take_over"], false, "{source}");
        assert_eq!(draft["failure"], "exit code 3", "{source}");
        assert!(draft["taken_over_at"].is_string(), "{source}");
        assert_eq!(session_id(&resumed, "draft"), session, "{source}");
        assert!(earlier_of(draft).is_empty(), "{source}");
        // Approve and Refuse still answer 409; Step done ends it.
        let (status, _) = setup.approve(id, "draft").await;
        assert_eq!(status, StatusCode::CONFLICT, "{source}");
        let terminal = terminal_id(&resumed, "draft");
        setup.type_line(&terminal, "reply_marked the finished draft");
        setup.session_file_holds("the finished draft").await;
        let (status, body) = setup.done(id, "draft").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let done = setup.finished(id).await;
        assert_eq!(done["status"], "done", "{source}: {done:#}");
    }
}

#[tokio::test]
async fn resume_of_an_interactive_step_that_had_no_session_yet_opens_a_terminal_on_its_prompt() {
    let setup = Setup::faked().await;
    // oh-my-pi has not named its session (no state file yet).
    let id = setup
        .run(&[tui_step("talk", "omp", "FAKE_NO_STATE talk", "")])
        .await;
    let detail = setup
        .wait_for(id, "the step to wait with a Terminal", |detail| {
            row(detail, "talk")["terminal"].is_object()
        })
        .await;
    let first = terminal_id(&detail, "talk");
    assert_eq!(row(&detail, "talk")["session"], Value::Null);
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let resumed = setup
        .wait_for(id, "a new Terminal to run", |detail| {
            let terminal = &row(detail, "talk")["terminal"];
            terminal["state"] == "running" && terminal["id"] != first.as_str()
        })
        .await;
    // Opened with the step's prompt, as on its first run; its session is
    // unknown, so no end of turn tells it the agent handed back.
    assert_eq!(resumed["status"], "running", "{resumed:#}");
    assert_eq!(row(&resumed, "talk")["waiting_for"], Value::Null);
    assert_eq!(row(&resumed, "talk")["session"], Value::Null);
    assert!(earlier_of(row(&resumed, "talk")).is_empty());
    // It runs the step's prompt as a new session (a resume of a session
    // there is none of would have been refused), which the Source names.
    let terminal = terminal_id(&resumed, "talk");
    setup.type_line(&terminal, "session");
    setup
        .wait_for(id, "the session to be known", |detail| {
            row(detail, "talk")["session"].is_object()
        })
        .await;
    let (status, body) = setup.done(id, "talk").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let done = setup.finished(id).await;
    assert!(
        deliverable(&done, "talk").starts_with("new session "),
        "{done:#}"
    );
}

#[tokio::test]
async fn resume_of_a_repeated_step_keeps_its_done_items_and_runs_the_stopped_one_again() {
    let setup = Setup::faked().await;
    let (marker, release) = setup.wait_until("t2");
    let block = items_block(&[
        ("t1", &[], "do t1"),
        ("t2", &[], &format!("do t2 {marker}")),
        ("t3", &[], "do t3"),
    ]);
    let id = setup.run_items(&block, "").await;
    let running = setup
        .wait_for(id, "t2 to run with its session", |detail| {
            row(detail, "implement")["items"]
                .as_array()
                .is_some_and(|items| {
                    items.len() == 3
                        && items[1]["status"] == "running"
                        && items[1]["session"].is_object()
                })
        })
        .await;
    let killed = item_row(&running, "implement", "t2")["session"]["session_id"]
        .as_str()
        .unwrap()
        .to_string();
    let first = item_row(&running, "implement", "t1").clone();
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let stopped = setup.detail(id).await;
    assert_eq!(
        item_statuses(&stopped, "implement"),
        ["done", "stopped", "pending"]
    );

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let resumed = setup.detail(id).await;
    assert_eq!(resumed["status"], "running", "{resumed:#}");
    assert_eq!(resumed["ended_at"], Value::Null);
    assert_eq!(
        item_statuses(&resumed, "implement"),
        ["done", "running", "pending"]
    );
    let step = row(&resumed, "implement");
    assert_eq!(step["status"], "running");
    assert_eq!(step["ended_at"], Value::Null);
    // The done item is as it was; the current one has its killed session
    // as an earlier one.
    assert_eq!(item_row(&resumed, "implement", "t1"), &first);
    assert_eq!(
        earlier_of(item_row(&resumed, "implement", "t2")),
        [(killed.clone(), "resume".to_string(), None)]
    );

    // Released only now: earlier, the resumed item could end before the
    // assertions above read it running.
    std::fs::write(&release, "").unwrap();
    let done = setup.finished(id).await;
    assert_eq!(done["status"], "done", "{done:#}");
    assert_eq!(item_statuses(&done, "implement"), ["done", "done", "done"]);
    let second = item_row(&done, "implement", "t2");
    assert_ne!(second["session"]["session_id"], killed.as_str());
    assert_eq!(item_row(&done, "implement", "t1"), &first);
    assert!(earlier_of(item_row(&done, "implement", "t3")).is_empty());
    let text = deliverable(&done, "implement");
    let (one, two, three) = (
        text.find("#### t1").unwrap(),
        text.find("#### t2").unwrap(),
        text.find("#### t3").unwrap(),
    );
    assert!(one < two && two < three, "{text}");
}

#[tokio::test]
async fn resume_of_a_gated_repeated_step_waits_for_the_items_gate_again_and_the_next_item_follows_its_approval()
 {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    let id = setup.run_items_with(&block, "", "gate: true").await;
    let waiting = setup
        .wait_for(id, "the gate of t1", |detail| {
            maybe_item(detail, "implement", "t1")["waiting_for"] == "gate"
        })
        .await;
    let first = item_row(&waiting, "implement", "t1").clone();
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let stopped = setup.detail(id).await;
    assert_eq!(item_statuses(&stopped, "implement"), ["stopped", "pending"]);

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let resumed = setup.detail(id).await;
    assert_eq!(resumed["status"], "waiting", "{resumed:#}");
    assert_eq!(resumed["ended_at"], Value::Null);
    assert_eq!(item_statuses(&resumed, "implement"), ["waiting", "pending"]);
    assert_eq!(row(&resumed, "implement")["status"], "waiting");
    assert_eq!(item_row(&resumed, "implement", "t1")["waiting_for"], "gate");
    // Nothing ran again: the item keeps its session and deliverable.
    let item = item_row(&resumed, "implement", "t1");
    assert_eq!(item["session"], first["session"]);
    assert_eq!(item["deliverable"], first["deliverable"]);
    assert!(earlier_of(item).is_empty());
    assert_eq!(item["ended_at"], Value::Null);

    let (status, body) = setup.approve_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup
        .wait_for(id, "the gate of t2", |detail| {
            maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;
    let (status, body) = setup.approve_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let done = setup.finished(id).await;
    assert_eq!(done["status"], "done", "{done:#}");
}

#[tokio::test]
async fn resume_of_an_interactive_item_reopens_its_terminal_linked_to_the_item() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
        let id = setup
            .run_interactive_items(source, &block, "permissions: edits")
            .await;
        let detail = setup.waiting_on_item(id, "t1").await;
        let session = item_session_id(&detail, "implement", "t1");
        setup.replies(source, &session, 1).await;
        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        assert_eq!(setup.terminal_count().await, 0, "{source}");

        let (status, body) = setup.resume(id).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let resumed = setup
            .wait_for(id, "the Terminal of t1 to run", |detail| {
                maybe_item(detail, "implement", "t1")["terminal"]["state"] == "running"
            })
            .await;
        assert_eq!(
            item_statuses(&resumed, "implement"),
            ["waiting", "pending"],
            "{source}"
        );
        assert_eq!(
            item_session_id(&resumed, "implement", "t1"),
            session,
            "{source}"
        );
        let terminal = item_terminal_id(&resumed, "implement", "t1");
        assert_eq!(
            setup.terminal(&terminal).await["workflow"],
            item_link(id, &resumed, "t1"),
            "{source}"
        );
        // Ended like any item, it lets the next one open.
        setup
            .say_and_end(id, "t1", &terminal, "the work of t1")
            .await;
        let next = setup.waiting_on_item(id, "t2").await;
        assert_eq!(
            item_statuses(&next, "implement"),
            ["done", "waiting"],
            "{source}"
        );
    }
}

#[tokio::test]
async fn resume_of_a_repeated_step_stopped_between_two_items_starts_the_next_one() {
    let setup = Setup::faked().await;
    let (marker, release) = setup.wait_until("t1");
    let block = items_block(&[
        ("t1", &[], &format!("do t1 {marker}")),
        ("t2", &[], "do t2"),
    ]);
    let id = setup.run_items(&block, "").await;
    setup.hanging(1).await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // A stop that landed after t1 was done and before t2 started: t1 done,
    // the step `stopped` with no item to put back.
    {
        let conn = archive::open(&setup.db_path).unwrap();
        conn.execute(
            "UPDATE workflow_items SET status = 'done', deliverable = 'the work of t1',
                    stopped_from = NULL
             WHERE workflow_id = ?1 AND item_id = 't1'",
            rusqlite::params![id],
        )
        .unwrap();
    }
    std::fs::write(&release, "").unwrap();

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let done = setup.finished(id).await;
    assert_eq!(done["status"], "done", "{done:#}");
    assert_eq!(item_statuses(&done, "implement"), ["done", "done"]);
    assert_eq!(
        item_row(&done, "implement", "t1")["deliverable"],
        "the work of t1"
    );
    assert!(item_row(&done, "implement", "t2")["session"].is_object());
}

#[tokio::test]
async fn resume_keeps_failed_steps_failed_and_starts_the_pending_steps_whose_needs_are_done() {
    let setup = Setup::faked().await;
    let (marker, release) = setup.wait_until("slow");
    let id = setup
        .run(&[
            step_with("bad", "omp", "FAKE_EXIT_3 break", ""),
            step_with("slow", "omp", &format!("{marker} Work."), ""),
            step_with("after", "omp", "After.", "needs: [slow]"),
            step_with("never", "omp", "Never.", "needs: [bad]"),
        ])
        .await;
    setup.hanging(1).await;
    setup
        .wait_for(id, "bad to fail", |detail| {
            row(detail, "bad")["status"] == "failed"
        })
        .await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // Retry applies again once the Workflow is not stopped: only that
    // changes in the failed step.
    let mut bad = row(&setup.detail(id).await, "bad").clone();
    assert_eq!(bad["can_retry"], false);
    bad["can_retry"] = json!(true);
    std::fs::write(&release, "").unwrap();

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup
        .wait_for(id, "after to finish", |detail| {
            row(detail, "after")["status"] == "done"
        })
        .await;
    assert_eq!(row(&detail, "bad"), &bad);
    assert_eq!(row(&detail, "slow")["status"], "done");
    assert_eq!(row(&detail, "never")["status"], "pending");
    // Nothing is left that can run: the Workflow failed, with an end date.
    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert!(detail["ended_at"].is_string(), "{detail:#}");
    assert_eq!(detail["stop_reason"], Value::Null);
}

#[tokio::test]
async fn resume_of_a_workflow_a_previous_serve_left_waiting_puts_the_gate_back_with_its_deliverable()
 {
    use encordia_core::execution::StepStatus;
    let mut id = 0;
    let setup = Setup::faked_after(|conn, project_id| {
        let steps = [
            step_with("draft", "omp", "Write.", "gate: true"),
            step_with("last", "omp", "Finish.", "needs: [draft]"),
        ];
        let now = "2026-09-20T09:00:00Z".parse().unwrap();
        id = archive::create_workflow(
            conn,
            &archive::NewWorkflow {
                includes: Default::default(),
                project_id,
                template_name: "flow".to_string(),
                template_text: template_of(&steps),
                name: "left behind".to_string(),
                cwd: "/tmp".to_string(),
                workflow_inputs: Default::default(),
                start: None,
                steps: ["draft", "last"]
                    .iter()
                    .map(|step_id| archive::NewWorkflowStep {
                        step_id: step_id.to_string(),
                        source: "omp".to_string(),
                        input: None,
                    })
                    .collect(),
            },
            now,
        )
        .unwrap();
        archive::update_workflow_step(
            conn,
            &archive::StepUpdate {
                workflow_id: id,
                step_id: "draft".to_string(),
                status: StepStatus::Waiting,
                session_id: Some("a-session".to_string()),
                deliverable: Some("the deliverable".to_string()),
                failure: None,
                workflow_ends: false,
                taken_over: false,
                retried: false,
                item: None,
                diff: archive::DiffUpdate::default(),
                freeze: Vec::new(),
                state: None,
                clears_warning: false,
            },
            now,
        )
        .unwrap();
    })
    .await;
    // The engine stopped it when it started, as `serve`'s restart does.
    let stopped = setup.stopped(id).await;
    assert_eq!(stopped["stop_reason"], "serve");

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let resumed = setup.detail(id).await;
    assert_eq!(resumed["status"], "waiting", "{resumed:#}");
    assert_eq!(resumed["stop_reason"], Value::Null);
    assert_eq!(resumed["ended_at"], Value::Null);
    let draft = row(&resumed, "draft");
    assert_eq!(draft["waiting_for"], "gate");
    assert_eq!(draft["deliverable"], "the deliverable");
    assert_eq!(session_id(&resumed, "draft"), "a-session");
    let (status, body) = setup.approve(id, "draft").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let done = setup.finished(id).await;
    assert_eq!(done["status"], "done", "{done:#}");
    assert!(deliverable(&done, "last").contains("the deliverable"));
}

#[tokio::test]
async fn resume_of_a_workflow_the_engines_shutdown_stopped_runs_the_killed_step_again() {
    let setup = Setup::faked().await;
    let (marker, release) = setup.wait_until("work");
    let id = setup
        .run(&[step_with("work", "omp", &format!("{marker} Do it."), "")])
        .await;
    setup.hanging(1).await;
    setup.workflows.shutdown().await;
    let stopped = setup.detail(id).await;
    assert_eq!(stopped["stop_reason"], "serve", "{stopped:#}");
    std::fs::write(&release, "").unwrap();

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let done = setup.finished(id).await;
    assert_eq!(done["status"], "done", "{done:#}");
    assert_eq!(done["stop_reason"], Value::Null);
    assert_eq!(earlier_of(row(&done, "work")).len(), 1);
}

#[tokio::test]
async fn resume_of_a_workflow_stopped_before_schema_v6_runs_its_autonomous_steps_again() {
    let setup = Setup::faked().await;
    // A step waiting for its gate, which a `serve` before v6 stopped
    // without saying what it was doing.
    let id = setup.seed_waiting(
        &[
            step_with("draft", "omp", "Write.", "gate: true"),
            step_with("last", "omp", "Finish.", "needs: [draft]"),
        ],
        "draft",
        false,
    );
    {
        let conn = archive::open(&setup.db_path).unwrap();
        conn.execute(
            "UPDATE workflow_steps SET status = 'stopped', ended_at = '2026-09-20T09:10:00Z',
                    stopped_from = NULL
             WHERE workflow_id = ?1 AND step_id = 'draft'",
            rusqlite::params![id],
        )
        .unwrap();
        conn.execute(
            "UPDATE workflows SET stop_reason = 'serve', ended_at = '2026-09-20T09:10:00Z'
             WHERE id = ?1",
            rusqlite::params![id],
        )
        .unwrap();
    }

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup
        .wait_for(id, "the gate of the new run", |detail| {
            row(detail, "draft")["waiting_for"] == "gate"
        })
        .await;
    let draft = row(&detail, "draft");
    // A new run, not the old deliverable: the old session is an earlier one.
    assert_ne!(session_id(&detail, "draft"), "a-session");
    assert_eq!(
        earlier_of(draft),
        [("a-session".to_string(), "resume".to_string(), None)]
    );
    assert_ne!(draft["deliverable"], "the deliverable");
    assert!(deliverable(&detail, "draft").contains("Write."));
}

#[tokio::test]
async fn resume_of_a_step_a_gate_refusal_was_resuming_runs_it_from_its_prompt() {
    let setup = Setup::faked().await;
    // The first run does not hang (its file exists); the run again after
    // the Resume hangs until the test looks at it.
    let (hang_marker, release) = setup.wait_until("draft");
    std::fs::write(&release, "").unwrap();
    let id = setup
        .run(&[step_with(
            "draft",
            "claude-code",
            &format!("{hang_marker} Write."),
            "gate: true",
        )])
        .await;
    let first = setup.waiting(id, "draft").await;
    let session = session_id(&first, "draft");
    // The refusal's resume hangs: it is running when the Stop kills it.
    let (status, body) = setup.refuse(id, "draft", "FAKE_HANG redo").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup.hanging(1).await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    std::fs::remove_file(&release).unwrap();

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // While it runs again, the deliverable of the killed run is gone.
    let running = setup
        .wait_for(id, "draft to run again", |detail| {
            row(detail, "draft")["status"] == "running"
        })
        .await;
    assert_eq!(row(&running, "draft")["deliverable"], Value::Null);
    std::fs::write(&release, "").unwrap();
    let detail = setup
        .wait_for(id, "the gate of the new run", |detail| {
            row(detail, "draft")["waiting_for"] == "gate"
        })
        .await;
    // The comment is not replayed: a new session from the prompt, the
    // interrupted one kept as an earlier session.
    let draft = row(&detail, "draft");
    assert_ne!(session_id(&detail, "draft"), session);
    assert_eq!(earlier_of(draft), [(session, "resume".to_string(), None)]);
    let text = deliverable(&detail, "draft");
    assert!(text.contains("Write."), "{text}");
    assert!(!text.contains("redo"), "{text}");
    assert!(!text.contains("--resume"), "{text}");
}

#[tokio::test]
async fn a_gate_refused_after_a_resume_resumes_the_session_and_asks_again_and_a_refusal_that_adds_no_reply_fails()
 {
    for (comment, fails) in [("redo it", false), ("FAKE_NO_REPLY redo it", true)] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[step_with("draft", "omp", "Write.", "gate: true")])
            .await;
        let waiting = setup.waiting(id, "draft").await;
        let session = session_id(&waiting, "draft");
        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        let (status, body) = setup.resume(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

        let (status, body) = setup.refuse(id, "draft", comment).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{comment}: {body}");
        if fails {
            // The resume added no Marked reply: the old one is not handed back.
            let detail = setup.finished(id).await;
            assert_eq!(row(&detail, "draft")["status"], "failed", "{detail:#}");
            assert_eq!(row(&detail, "draft")["failure"], NO_NEW_MARKED_REPLY);
        } else {
            let detail = setup
                .wait_for(id, "the gate to be asked again", |detail| {
                    deliverable_contains(detail, "draft", "redo it")
                })
                .await;
            assert_eq!(session_id(&detail, "draft"), session);
            assert_eq!(row(&detail, "draft")["waiting_for"], "gate");
        }
    }
}

#[tokio::test]
async fn resume_whose_program_or_terminal_cannot_start_fails_that_step_with_the_reason_as_at_launch()
 {
    let setup = Setup::faked().await;
    let (marker, _release) = setup.wait_until("never");
    let autonomous = setup
        .run(&[
            step_with("work", "omp", &format!("{marker} Work."), ""),
            step_with("after", "omp", "After.", "needs: [work]"),
        ])
        .await;
    setup.hanging(1).await;
    let interactive = setup
        .run(&[
            tui_step("talk", "omp", "Talk.", ""),
            step_with("later", "omp", "Later.", "needs: [talk]"),
        ])
        .await;
    setup.waiting_with_terminal(interactive, "talk").await;
    for id in [autonomous, interactive] {
        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }
    let killed = session_id(&setup.detail(autonomous).await, "work");
    let bin = setup.db_path.parent().unwrap().join("bin");
    std::fs::remove_file(bin.join("omp")).unwrap();
    std::fs::remove_file(bin.join("omp-tui")).unwrap();

    for id in [autonomous, interactive] {
        let (status, body) = setup.resume(id).await;
        // As at launch: the step fails, the resume itself is not refused.
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }

    let detail = setup.detail(autonomous).await;
    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert!(detail["ended_at"].is_string());
    assert_eq!(detail["stop_reason"], Value::Null);
    let work = row(&detail, "work");
    assert_eq!(work["status"], "failed");
    assert!(work["failure"].as_str().unwrap().contains("not found"));
    assert!(work["ended_at"].is_string());
    // It never ran again: the killed session is still the step's own.
    assert_eq!(session_id(&detail, "work"), killed);
    assert!(earlier_of(work).is_empty());
    assert_eq!(row(&detail, "after")["status"], "pending");
    let detail = setup.detail(interactive).await;
    assert_eq!(detail["status"], "failed", "{detail:#}");
    let talk = row(&detail, "talk");
    assert_eq!(talk["status"], "failed");
    assert!(talk["failure"].as_str().unwrap().contains("not found"));
    assert_eq!(talk["terminal"], Value::Null);
    assert_eq!(row(&detail, "later")["status"], "pending");
}

#[tokio::test]
async fn resume_answers_409_unless_the_workflow_is_stopped_and_changes_nothing() {
    let setup = Setup::faked().await;
    let running = setup
        .run(&[step_with("hang", "omp", "do it FAKE_HANG", "")])
        .await;
    setup.hanging(1).await;
    let done = setup.run(&[step_with("only", "omp", "do it", "")]).await;
    setup.finished(done).await;
    let failed = setup
        .run(&[step_with("only", "omp", "FAKE_EXIT_3 do it", "")])
        .await;
    setup.finished(failed).await;
    let stopped = setup
        .run(&[step_with("hang", "omp", "do it FAKE_HANG", "")])
        .await;
    setup.hanging(2).await;
    let (status, body) = setup.stop(stopped).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    for (id, what) in [(running, "running"), (done, "done"), (failed, "failed")] {
        let before = setup.detail(id).await;
        let (status, body) = setup.resume(id).await;
        assert_eq!(status, StatusCode::CONFLICT, "{what}: {body}");
        assert!(body.contains("not stopped"), "{what}: {body}");
        assert_eq!(setup.detail(id).await, before, "{what}");
    }

    // Once resumed, it is not stopped any more.
    let (status, body) = setup.resume(stopped).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = setup.resume(stopped).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // Only one new process ran for it.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(setup.hung_pids().len(), 3);
}

#[tokio::test]
async fn resume_answers_409_while_the_stop_is_still_ending_its_processes() {
    // The process ignores SIGTERM and the grace before SIGKILL is out of
    // reach: the Stop ends only when the test kills the process itself.
    let setup = Setup::start_graced(Duration::from_secs(3600)).await;
    let id = setup
        .run(&[step_with("stubborn", "omp", "do it FAKE_STUBBORN", "")])
        .await;
    let pids = setup.hanging(1).await;

    let stopping = setup.stop(id);
    let resuming = async {
        // The stop is recorded first, its processes are still there.
        setup.stopped(id).await;
        assert!(pids.iter().all(|pid| is_alive(*pid)));
        let refused = setup.resume(id).await;
        // Ending the process is what lets the Stop answer.
        for pid in &pids {
            // SAFETY: only sends SIGKILL to the fake's process group.
            unsafe { libc::killpg(*pid, libc::SIGKILL) };
        }
        refused
    };
    let ((stop_status, _), (resume_status, resume_body)) = tokio::join!(stopping, resuming);

    assert_eq!(stop_status, StatusCode::NO_CONTENT);
    assert_eq!(resume_status, StatusCode::CONFLICT, "{resume_body}");
    assert!(resume_body.contains("still ending"), "{resume_body}");
    // Once the Stop answered, nothing holds the Resume back.
    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // The new run ignores SIGTERM too: end it as the first one.
    for pid in setup.hanging(2).await {
        // SAFETY: as above; the first one is gone already.
        unsafe { libc::killpg(pid, libc::SIGKILL) };
    }
}

#[tokio::test]
async fn resume_answers_422_for_a_directory_or_a_skill_that_is_gone_and_changes_nothing() {
    let setup = Setup::faked().await;
    setup.write_skill("grilling");
    setup.write_skill("review");
    let (marker, release) = setup.wait_until("work");
    // `spec` is done, `work` runs, `last` is pending.
    let id = setup
        .run(&[
            step_with("spec", "omp", "Write.", "skills: [grilling]"),
            step_with(
                "work",
                "omp",
                &format!("{marker} Work."),
                "needs: [spec]\nskills: [tdd]",
            ),
            step_with("last", "omp", "Finish.", "needs: [work]\nskills: [review]"),
        ])
        .await;
    setup.hanging(1).await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let stopped = setup.detail(id).await;
    std::fs::write(&release, "").unwrap();
    let skills = setup.repo.join(".agents/skills");

    // The directory first.
    let hidden = setup.repo.with_file_name("repo-away");
    std::fs::rename(&setup.repo, &hidden).unwrap();
    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("does not exist"), "{body}");
    std::fs::rename(&hidden, &setup.repo).unwrap();
    assert_eq!(setup.detail(id).await, stopped);

    // A skill of a pending step is gone: `last` could not start.
    std::fs::remove_dir_all(skills.join("review")).unwrap();
    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("review"), "{body}");
    assert_eq!(setup.detail(id).await, stopped);

    // A skill of the step to run again is gone: its new session needs it.
    setup.write_skill("review");
    std::fs::remove_dir_all(skills.join("tdd")).unwrap();
    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("work") && body.contains("tdd"), "{body}");
    assert_eq!(setup.detail(id).await, stopped);
    assert_eq!(setup.hung_pids().len(), 1);

    // The skill of a done step is never needed again.
    setup.write_skill("tdd");
    std::fs::remove_dir_all(skills.join("grilling")).unwrap();
    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let done = setup.finished(id).await;
    assert_eq!(done["status"], "done", "{done:#}");
    let last = deliverable(&done, "last");
    assert!(last.contains("`.agents/skills/review/SKILL.md`"), "{last}");
}

#[tokio::test]
async fn resume_answers_422_naming_a_source_serve_does_not_index_and_changes_nothing() {
    // Workflows an earlier `serve` ran on both Sources and stopped; this
    // one indexes oh-my-pi only.
    let seed = |conn: &mut rusqlite::Connection, project_id: i64, stopped_source: &str| {
        use encordia_core::execution::{StepStatus, StopReason};
        let steps = [
            step_with("draft", stopped_source, "do draft", ""),
            step_with("last", "claude-code", "do last", "needs: [draft]"),
        ];
        let now = "2026-09-20T09:00:00Z".parse().unwrap();
        let id = archive::create_workflow(
            conn,
            &archive::NewWorkflow {
                includes: Default::default(),
                project_id,
                template_name: "flow".to_string(),
                template_text: template_of(&steps),
                name: stopped_source.to_string(),
                cwd: "/tmp".to_string(),
                workflow_inputs: Default::default(),
                start: None,
                steps: [(stopped_source, "draft"), ("claude-code", "last")]
                    .iter()
                    .map(|(source, step_id)| archive::NewWorkflowStep {
                        step_id: step_id.to_string(),
                        source: source.to_string(),
                        input: None,
                    })
                    .collect(),
            },
            now,
        )
        .unwrap();
        archive::update_workflow_step(
            conn,
            &archive::StepUpdate {
                workflow_id: id,
                step_id: "draft".to_string(),
                status: StepStatus::Running,
                session_id: None,
                deliverable: None,
                failure: None,
                workflow_ends: false,
                taken_over: false,
                retried: false,
                item: None,
                diff: archive::DiffUpdate::default(),
                freeze: Vec::new(),
                state: None,
                clears_warning: false,
            },
            now,
        )
        .unwrap();
        archive::stop_workflow(conn, id, StopReason::Serve, now, &[]).unwrap();
        id
    };
    let mut ids = Vec::new();
    let setup = Setup::start((true, true, true), &[Source::Omp], |conn, project_id| {
        ids.push(seed(conn, project_id, "omp"));
        ids.push(seed(conn, project_id, "claude-code"));
        ids.push(seed(conn, project_id, "opencode"));
    })
    .await;
    let [pending_source, resumed_source, opencode_source] = ids[..] else {
        panic!("three Workflows were seeded");
    };

    for (id, named) in [
        (pending_source, "claude-code (steps last)"),
        (resumed_source, "claude-code (steps draft, last)"),
        (opencode_source, "opencode (steps draft)"),
    ] {
        let before = setup.detail(id).await;

        let (status, body) = setup.resume(id).await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(body.contains(named), "{body}");
        assert_eq!(setup.detail(id).await, before);
    }
}

#[tokio::test]
async fn resume_answers_404_for_an_unknown_workflow_or_malformed_id() {
    let setup = Setup::faked().await;
    for workflow in ["9999", "abc", "-1"] {
        let (status, body) = setup
            .send("POST", &format!("/api/workflows/{workflow}/resume"), None)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{workflow}: {body}");
    }
}

#[tokio::test]
async fn a_request_of_a_run_the_stop_ended_does_not_touch_the_run_the_resume_started() {
    use crate::workflows::{ProcessFailure, Request, Unit};
    let setup = Setup::faked().await;
    let (marker, _release) = setup.wait_until("never");
    let id = setup
        .run(&[step_with("work", "omp", &format!("{marker} Work."), "")])
        .await;
    setup.hanging(1).await;
    let first = setup
        .wait_for(id, "work to run with its session", |detail| {
            row(detail, "work")["session"].is_object()
        })
        .await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup.hanging(2).await;
    let second = setup
        .wait_for(id, "the new run to name its session", |detail| {
            row(detail, "work")["session"].is_object()
                && session_id(detail, "work") != session_id(&first, "work")
        })
        .await;

    // What the threads of the killed process may still say once the Resume
    // runs the step again: its exit, and the session it printed.
    let requests = &setup.workflows.requests;
    let unit = Unit::step("work");
    requests
        .send(Request::SessionKnown {
            workflow_id: id,
            epoch: 1,
            unit: unit.clone(),
            session_id: session_id(&first, "work"),
        })
        .unwrap();
    requests
        .send(Request::Exited {
            workflow_id: id,
            epoch: 1,
            unit,
            failure: Some(ProcessFailure::Exit("killed by signal 15".to_string())),
            fallback: None,
        })
        .unwrap();
    // The manager handles requests in order: this answer comes after both.
    let (status, body) = setup.approve(id, "work").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    let detail = setup.detail(id).await;
    let work = row(&detail, "work");
    assert_eq!(work["status"], "running", "{detail:#}");
    assert_eq!(work["failure"], Value::Null);
    assert_eq!(session_id(&detail, "work"), session_id(&second, "work"));
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

// --- Step input (ticket #145, spec #141): the frozen text reaches every
// prompt a session gets.

/// What a user typed for a step: several lines, a list, a trailing space.
const IDEA: &str = "Add a dark mode\n\n- tables too\n  - and charts ";

/// The prompt a fake Source echoed in its Reply: everything after
/// `prompt:`, up to the closing tag of the Marked reply, if any.
fn echoed_prompt(reply: &str) -> &str {
    let prompt = reply
        .split_once("\nprompt:\n")
        .unwrap_or_else(|| panic!("no prompt in {reply:?}"))
        .1;
    prompt.strip_suffix("\n</deliverable>").unwrap_or(prompt)
}

/// The step's own part of an echoed prompt: everything after the deliverable
/// instruction that follows the Inlined skills.
fn step_part(reply: &str) -> &str {
    let (_, after) = echoed_prompt(reply)
        .split_once("steps that come next.\n\n")
        .unwrap_or_else(|| panic!("no deliverable instruction in {reply:?}"));
    after
}

impl Setup {
    /// Writes the template `flow` made of `steps` and launches it with
    /// `inputs` (an object from step id to text).
    async fn run_with_inputs(&self, steps: &[String], inputs: Value) -> i64 {
        self.write_template("flow", &template_of(steps));
        self.launch_ok(json!({ "inputs": inputs })).await
    }
}

#[tokio::test]
async fn an_autonomous_step_gets_its_text_in_an_input_section_or_in_place_of_its_placeholder_and_a_step_without_input_gets_neither()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run_with_inputs(
                &[
                    step_with("asks", source, "Plan it.", "input: The idea"),
                    step_with(
                        "placed",
                        source,
                        "Plan {{input}} now, then {{ input }} again.",
                        "input: The idea",
                    ),
                    step_with("plain", source, "Plan nothing.", ""),
                ],
                json!({ "asks": IDEA, "placed": "the {{input}} text" }),
            )
            .await;

        let detail = setup.finished(id).await;

        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        // Not placed: an `## Input` section with the text verbatim, after
        // the deliverable note.
        let asks = deliverable(&detail, "asks");
        assert!(
            step_part(&asks).starts_with("Plan it.\n\n"),
            "{source}: {asks}"
        );
        assert!(
            asks.ends_with(&format!("\n\n## Input\n\n{IDEA}\nend")),
            "{source}: {asks}"
        );
        // Placed: every placeholder replaced in one pass (the text is not
        // scanned again), and no `## Input` section.
        let placed = deliverable(&detail, "placed");
        assert!(
            step_part(&placed)
                .starts_with("Plan the {{input}} text now, then the {{input}} text again.\n"),
            "{source}: {placed}"
        );
        assert!(!placed.contains("## Input"), "{source}: {placed}");
        // No input: exactly the prompt it got before.
        let plain = deliverable(&detail, "plain");
        assert!(!plain.contains("## Input"), "{source}: {plain}");
        assert_eq!(
            echoed_prompt(&plain),
            "Give this session's deliverable in one reply, between a line `<deliverable>` and a line `</deliverable>`; the last reply holding one is handed to the steps that come next.\n\nPlan nothing.\nend",
            "{source}"
        );
    }
}

#[tokio::test]
async fn a_later_step_gets_its_own_text_before_the_deliverables_of_its_needs() {
    let setup = Setup::faked().await;
    let id = setup
        .run_with_inputs(
            &[
                step_with("first", "omp", "Write.", ""),
                step_with("second", "omp", "Split.", "needs: [first]\ninput: Audience"),
            ],
            json!({ "second": "Maintainers" }),
        )
        .await;

    let detail = setup.finished(id).await;

    let second = deliverable(&detail, "second");
    assert!(
        second.contains(
            "\n\n## Input\n\nMaintainers\n\n## Deliverables of previous steps\n\n### first\n\n"
        ),
        "{second}"
    );
    // The first step's own prompt is not touched by the second one's text.
    assert!(!deliverable(&detail, "first").contains("Maintainers"));
}

#[tokio::test]
async fn an_interactive_steps_terminal_opens_on_a_prompt_that_holds_its_text() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run_with_inputs(
                &[
                    tui_step("talk", source, "Talk it over.", "input: The idea"),
                    tui_step(
                        "placed",
                        source,
                        "Talk about {{input}}.",
                        "needs: [talk]\ninput: The idea",
                    ),
                ],
                json!({ "talk": IDEA, "placed": "dark mode" }),
            )
            .await;

        let detail = setup.waiting_with_terminal(id, "talk").await;
        let replies = setup.replies(source, &session_id(&detail, "talk"), 1).await;
        let reply = replies.last().unwrap();

        assert!(reply.contains("\n\nTalk it over.\n\n"), "{source}: {reply}");
        assert!(
            reply.ends_with(&format!("\n\n## Input\n\n{IDEA}\nend\n</deliverable>")),
            "{source}: {reply}"
        );
        let terminal = terminal_id(&detail, "talk");
        setup
            .say_and_end_step(id, "talk", &terminal, "the talk")
            .await;

        let next = setup.waiting_with_terminal(id, "placed").await;
        let replies = setup.replies(source, &session_id(&next, "placed"), 1).await;
        let reply = replies.last().unwrap();
        assert!(
            step_part(reply).starts_with("Talk about dark mode.\n"),
            "{source}: {reply}"
        );
        assert!(!reply.contains("## Input"), "{source}: {reply}");
    }
}

impl Setup {
    /// Types `text` as a Reply into Terminal `terminal_id`, waits until the
    /// Source wrote it and ends step `step` with "Step done".
    async fn say_and_end_step(&self, id: i64, step: &str, terminal_id: &str, text: &str) {
        self.type_line(terminal_id, &format!("reply_marked {text}"));
        self.session_file_holds(text).await;
        let (status, body) = self.done(id, step).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }
}

#[tokio::test]
async fn every_item_of_a_repeated_step_gets_the_steps_text_before_the_deliverables_and_its_own_section()
 {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    let marker = setup.reply_marker("items", &block);
    let id = setup
        .run_with_inputs(
            &[
                step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
                step_with(
                    "implement",
                    "omp",
                    "do implement",
                    "for_each: tickets\ninput: The branch",
                ),
            ],
            json!({ "implement": "Work on feat/dark" }),
        )
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    for item in ["t1", "t2"] {
        let text = item_row(&detail, "implement", item)["deliverable"]
            .as_str()
            .unwrap();
        assert!(
            text.contains(
                "\n\n## Input\n\nWork on feat/dark\n\n## Deliverables of previous steps\n\n### tickets\n\n"
            ),
            "{item}: {text}"
        );
        assert!(
            text.ends_with(&format!("\n\n## Item {item}\n\ndo {item}\nend")),
            "{item}: {text}"
        );
        assert_eq!(text.matches("## Input").count(), 1, "{item}: {text}");
    }
}

#[tokio::test]
async fn an_interactive_items_terminal_opens_on_a_prompt_that_holds_the_steps_text() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
        let marker = setup.reply_marker("items", &block);
        let id = setup
            .run_with_inputs(
                &[
                    step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
                    tui_step(
                        "implement",
                        source,
                        "do implement",
                        "for_each: tickets\ninput: The branch",
                    ),
                ],
                json!({ "implement": "Work on feat/dark" }),
            )
            .await;

        for item in ["t1", "t2"] {
            let detail = setup.waiting_on_item(id, item).await;
            let replies = setup
                .replies(source, &item_session_id(&detail, "implement", item), 1)
                .await;
            let reply = replies.last().unwrap();
            assert!(
                reply.contains(
                    "\n\n## Input\n\nWork on feat/dark\n\n## Deliverables of previous steps"
                ),
                "{source} {item}: {reply}"
            );
            assert!(
                reply.ends_with(&format!(
                    "\n\n## Item {item}\n\ndo {item}\nend\n</deliverable>"
                )),
                "{source} {item}: {reply}"
            );
            let terminal = item_terminal_id(&detail, "implement", item);
            setup
                .say_and_end(id, item, &terminal, &format!("the work of {item}"))
                .await;
        }
    }
}

/// What `write_front_matter_skill` gives the skill `tdd`: its text with a
/// front matter, and the heading of its Inlined skill in a prompt.
const FRONT_MATTER_SKILL: &str =
    "---\nname: tdd\ndescription: Test first.\n---\n\n# TDD\n\nWrite the failing test first.\n";
const FRONT_MATTER_SKILL_INLINED: &str =
    "# Skill `.agents/skills/tdd/SKILL.md`\n\n# TDD\n\nWrite the failing test first.\n\n# Step\n\n";

fn write_front_matter_skill(setup: &Setup) {
    std::fs::write(
        setup.repo.join(".agents/skills/tdd/SKILL.md"),
        FRONT_MATTER_SKILL,
    )
    .unwrap();
}

#[tokio::test]
async fn a_retry_runs_the_step_again_on_the_prompt_it_first_got_text_included() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        write_front_matter_skill(&setup);
        let (marker, release) = setup.fail_until("draft");
        let id = setup
            .run_with_inputs(
                &[step_with(
                    "draft",
                    source,
                    &format!("{marker} FAKE_SLEEP Write."),
                    "input: The idea\nskills: [tdd]",
                )],
                json!({ "draft": IDEA }),
            )
            .await;
        let failed = setup.finished(id).await;
        assert_eq!(failed["status"], "failed", "{source}: {failed:#}");
        let first = setup
            .replies(source, &session_id(&failed, "draft"), 1)
            .await;
        std::fs::write(&release, "").unwrap();

        let (status, body) = setup.retry(id, "draft").await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let done = setup.finished(id).await;
        assert_eq!(done["status"], "done", "{source}: {done:#}");
        let again = deliverable(&done, "draft");
        assert!(
            again.ends_with(&format!("\n\n## Input\n\n{IDEA}\nend")),
            "{source}: {again}"
        );
        assert!(
            echoed_prompt(&again).starts_with(FRONT_MATTER_SKILL_INLINED),
            "{source}: {again}"
        );
        assert_eq!(
            echoed_prompt(&again),
            echoed_prompt(first.last().unwrap()),
            "{source}"
        );
    }
}

#[tokio::test]
async fn a_resume_runs_the_killed_step_again_on_the_prompt_it_first_got_text_included() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        write_front_matter_skill(&setup);
        let (marker, release) = setup.wait_until("work");
        let id = setup
            .run_with_inputs(
                &[step_with(
                    "work",
                    source,
                    &format!("{marker} Do it."),
                    "input: The idea\nskills: [tdd]",
                )],
                json!({ "work": IDEA }),
            )
            .await;
        setup.hanging(1).await;
        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        std::fs::write(&release, "").unwrap();

        let (status, body) = setup.resume(id).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let done = setup.finished(id).await;
        assert_eq!(done["status"], "done", "{source}: {done:#}");
        let again = deliverable(&done, "work");
        assert!(
            again.ends_with(&format!("\n\n## Input\n\n{IDEA}\nend")),
            "{source}: {again}"
        );
        assert_eq!(
            echoed_prompt(&again),
            format!(
                "{FRONT_MATTER_SKILL_INLINED}Give this session's deliverable in one reply, between a line `<deliverable>` and a line `</deliverable>`; the last reply holding one is handed to the steps that come next.\n\n{marker} Do it.\n\n## Input\n\n{IDEA}\nend"
            ),
            "{source}"
        );
    }
}

#[tokio::test]
async fn a_resume_after_a_serve_restart_opens_a_terminal_without_a_session_on_the_text_the_archive_kept()
 {
    use encordia_core::execution::StepStatus;
    let mut id = 0;
    let setup = Setup::faked_after(|conn, project_id| {
        let steps = [tui_step("talk", "omp", "Talk it over.", "input: The idea")];
        let now = "2026-09-20T09:00:00Z".parse().unwrap();
        id = archive::create_workflow(
            conn,
            &archive::NewWorkflow {
                includes: Default::default(),
                project_id,
                template_name: "flow".to_string(),
                template_text: template_of(&steps),
                name: "left behind".to_string(),
                cwd: "/tmp".to_string(),
                workflow_inputs: Default::default(),
                start: None,
                steps: vec![archive::NewWorkflowStep {
                    step_id: "talk".to_string(),
                    source: "omp".to_string(),
                    input: Some("Add a dark mode".to_string()),
                }],
            },
            now,
        )
        .unwrap();
        archive::update_workflow_step(
            conn,
            &archive::StepUpdate {
                workflow_id: id,
                step_id: "talk".to_string(),
                status: StepStatus::Waiting,
                session_id: None,
                deliverable: None,
                failure: None,
                workflow_ends: false,
                taken_over: false,
                retried: false,
                item: None,
                diff: archive::DiffUpdate::default(),
                freeze: Vec::new(),
                state: None,
                clears_warning: false,
            },
            now,
        )
        .unwrap();
    })
    .await;
    setup.stopped(id).await;

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // The Terminal's Source wrote its session on the built prompt, which
    // holds the text reloaded from the Archive.
    setup
        .session_file_holds("## Input\\n\\nAdd a dark mode")
        .await;
}

// --- Workflow inputs (milestone 6i, spec #314, ticket #321): the frozen
// texts reach every prompt a session gets.

/// The Workflow inputs of the tests below: a one-line text, and a text that
/// itself holds placeholders and several lines.
const BRANCH: &str = "feat/dark-mode";
const FEATURE: &str = "A dark mode, {{branch}} first\n\n- tables too\n  - {{input}} ";

/// The template declaring the Workflow inputs `branch` and `idea` over
/// `steps`.
fn flow_with_inputs(steps: &[String]) -> String {
    format!(
        "version: 1\ninputs:\n  - id: branch\n    question: The branch to start from\n  - id: idea\n    question: The feature to build\nsteps:\n{}",
        steps.concat()
    )
}

impl Setup {
    /// Writes the template `flow` declaring `branch` and `idea` over
    /// `steps` and launches it with those two Workflow inputs.
    async fn run_with_workflow_inputs(&self, steps: &[String]) -> i64 {
        self.write_template("flow", &flow_with_inputs(steps));
        self.launch_ok(json!({ "workflow_inputs": { "branch": BRANCH, "idea": FEATURE } }))
            .await
    }
}

#[tokio::test]
async fn an_autonomous_step_gets_the_workflow_inputs_in_place_of_its_placeholders_in_one_pass() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run_with_workflow_inputs(&[
                step_with(
                    "plan",
                    source,
                    "Build {{idea}} from {{ branch }}, then {{branch}} again.",
                    "",
                ),
                step_with(
                    "second",
                    source,
                    "Review {{idea}}.",
                    "needs: [plan]\ndeliverables_from: []",
                ),
            ])
            .await;

        let detail = setup.finished(id).await;

        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        // The texts are inserted as written, never scanned again (the
        // `{{branch}}` and `{{input}}` they hold stay), and no section is
        // added for a Workflow input.
        let plan = deliverable(&detail, "plan");
        assert!(
            step_part(&plan).starts_with(&format!(
                "Build {FEATURE} from {BRANCH}, then {BRANCH} again."
            )),
            "{source}: {plan}"
        );
        assert!(!plan.contains("## Input"), "{source}: {plan}");
        let second = deliverable(&detail, "second");
        assert!(
            step_part(&second).starts_with(&format!("Review {FEATURE}.\n")),
            "{source}: {second}"
        );
    }
}

#[tokio::test]
async fn every_item_of_a_repeated_step_gets_the_workflow_inputs_in_the_steps_prompt_and_not_in_its_own_section()
 {
    let setup = Setup::faked().await;
    let block = items_block(&[("t1", &[], "do {{branch}} t1"), ("t2", &[], "do t2")]);
    let marker = setup.reply_marker("items", &block);
    let id = setup
        .run_with_workflow_inputs(&[
            step_with(
                "tickets",
                "omp",
                &format!("{marker} Split {{{{idea}}}}"),
                "",
            ),
            step_with(
                "implement",
                "omp",
                "Work on {{branch}}",
                "for_each: tickets",
            ),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    for item in ["t1", "t2"] {
        let text = item_row(&detail, "implement", item)["deliverable"]
            .as_str()
            .unwrap();
        assert!(
            step_part(text).starts_with(&format!("Work on {BRANCH}\n\n")),
            "{item}: {text}"
        );
    }
    // An item's own prompt is not substituted.
    let t1 = item_row(&detail, "implement", "t1")["deliverable"]
        .as_str()
        .unwrap();
    assert!(
        t1.ends_with("\n\n## Item t1\n\ndo {{branch}} t1\nend"),
        "{t1}"
    );
}

#[tokio::test]
async fn an_interactive_steps_terminal_opens_on_a_prompt_that_holds_the_workflow_inputs() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run_with_workflow_inputs(&[tui_step(
                "talk",
                source,
                "Talk about {{idea}} on {{branch}}.",
                "",
            )])
            .await;

        let detail = setup.waiting_with_terminal(id, "talk").await;
        let replies = setup.replies(source, &session_id(&detail, "talk"), 1).await;
        let reply = replies.last().unwrap();

        assert!(
            step_part(reply).starts_with(&format!("Talk about {FEATURE} on {BRANCH}.\n")),
            "{source}: {reply}"
        );
        assert!(!reply.contains("## Input"), "{source}: {reply}");
    }
}

/// What a previous `serve` left: the template with the Workflow inputs
/// `branch` and `idea` and one step, `work`, in `status`, the Workflow
/// inputs' texts in the Archive being `stored`.
fn left_behind_with_inputs(
    conn: &mut rusqlite::Connection,
    project_id: i64,
    status: encordia_core::execution::StepStatus,
    stored: &[(&str, &str)],
) -> i64 {
    let steps = [step_with(
        "work",
        "omp",
        "Build {{idea}} on {{branch}} and {{foo}}.",
        "",
    )];
    let now = "2026-09-20T09:00:00Z".parse().unwrap();
    let id = archive::create_workflow(
        conn,
        &archive::NewWorkflow {
            includes: Default::default(),
            project_id,
            template_name: "flow".to_string(),
            template_text: flow_with_inputs(&steps),
            name: "left behind".to_string(),
            cwd: "/tmp".to_string(),
            workflow_inputs: stored
                .iter()
                .map(|(id, text)| (id.to_string(), text.to_string()))
                .collect(),
            start: None,
            steps: vec![archive::NewWorkflowStep {
                step_id: "work".to_string(),
                source: "omp".to_string(),
                input: None,
            }],
        },
        now,
    )
    .unwrap();
    let failed = status == encordia_core::execution::StepStatus::Failed;
    archive::update_workflow_step(
        conn,
        &archive::StepUpdate {
            workflow_id: id,
            step_id: "work".to_string(),
            status,
            session_id: None,
            deliverable: None,
            failure: failed.then(|| "boom".to_string()),
            workflow_ends: failed,
            taken_over: false,
            retried: false,
            item: None,
            diff: archive::DiffUpdate::default(),
            freeze: Vec::new(),
            state: None,
            clears_warning: false,
        },
        now,
    )
    .unwrap();
    id
}

#[tokio::test]
async fn a_retry_after_a_serve_restart_runs_the_step_again_on_the_texts_the_archive_kept() {
    use encordia_core::execution::StepStatus::Failed;
    let mut id = 0;
    let setup = Setup::faked_after(|conn, project_id| {
        id = left_behind_with_inputs(
            conn,
            project_id,
            Failed,
            &[("branch", BRANCH), ("idea", FEATURE)],
        );
    })
    .await;

    let (status, body) = setup.retry(id, "work").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let done = setup.finished(id).await;
    assert_eq!(done["status"], "done", "{done:#}");
    // `{{foo}}` names no text: it stays as written.
    assert!(
        step_part(&deliverable(&done, "work"))
            .starts_with(&format!("Build {FEATURE} on {BRANCH} and {{{{foo}}}}.\n")),
        "{done:#}"
    );
}

#[tokio::test]
async fn a_resume_after_a_serve_restart_runs_the_killed_step_again_on_the_texts_the_archive_kept() {
    use encordia_core::execution::StepStatus::Running;
    let mut id = 0;
    let setup = Setup::faked_after(|conn, project_id| {
        id = left_behind_with_inputs(
            conn,
            project_id,
            Running,
            &[("branch", BRANCH), ("idea", FEATURE)],
        );
    })
    .await;
    setup.stopped(id).await;

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let done = setup.finished(id).await;
    assert_eq!(done["status"], "done", "{done:#}");
    assert!(
        step_part(&deliverable(&done, "work"))
            .starts_with(&format!("Build {FEATURE} on {BRANCH} and {{{{foo}}}}.\n")),
        "{done:#}"
    );
}

#[tokio::test]
async fn a_workflow_stored_without_texts_runs_its_prompt_as_written() {
    use encordia_core::execution::StepStatus::Failed;
    let mut id = 0;
    let setup = Setup::faked_after(|conn, project_id| {
        id = left_behind_with_inputs(conn, project_id, Failed, &[]);
    })
    .await;

    let (status, body) = setup.retry(id, "work").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let done = setup.finished(id).await;
    assert_eq!(done["status"], "done", "{done:#}");
    assert!(
        step_part(&deliverable(&done, "work"))
            .starts_with("Build {{idea}} on {{branch}} and {{foo}}.\n"),
        "{done:#}"
    );
}

// --- Parallel steps need git (ticket #167, spec #138): the launch, Retry and
// Resume checks.

/// A template with a parallel step: `spec`, then `each` once per item of
/// its deliverable, in parallel.
fn parallel_template() -> Vec<String> {
    vec![
        step("spec", ""),
        step("each", "for_each: spec\nparallel: true"),
    ]
}

impl Setup {
    /// Makes the repository a real git repository (it is just an empty
    /// `.git` directory until then), with its own identity and one commit
    /// (`README`) so that it has a `HEAD` items can start from.
    fn git_init(&self) {
        std::fs::remove_dir_all(self.repo.join(".git")).unwrap();
        self.git(&["init", "--quiet"]);
        self.git(&["config", "user.name", "Test"]);
        self.git(&["config", "user.email", "test@example.com"]);
        self.git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(self.repo.join("README"), "readme\n").unwrap();
        self.git(&["add", "README"]);
        self.git(&["commit", "--quiet", "-m", "initial"]);
    }

    /// Runs `git <args>` in the repository: its stdout.
    fn git(&self, args: &[&str]) -> String {
        self.git_in(&self.repo, args)
    }

    /// Runs `git <args>` in the working tree `dir` (the repository or one of
    /// its worktrees): its stdout.
    fn git_in(&self, dir: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    /// `git` is no longer on the `PATH` `serve` was given.
    fn take_git_off_the_path(&self) {
        std::fs::remove_file(self.git_bin.join("git")).unwrap();
    }

    /// Declares a project that is a plain directory (no repository) holding
    /// the template `flow`; returns its id and its root.
    fn declare_plain_project(&self, steps: &[String]) -> (i64, PathBuf) {
        let root = self.repo.parent().unwrap().join("plain");
        let templates = root.join(".encordia/workflows");
        std::fs::create_dir_all(&templates).unwrap();
        std::fs::write(templates.join("flow.yaml"), template_of(steps)).unwrap();
        let mut conn = archive::open(&self.db_path).unwrap();
        (archive::declare_project(&mut conn, &root).unwrap().id, root)
    }

    /// Launches `flow` in the plain project `project`.
    async fn launch_plain(&self, project: i64, root: &Path) -> (StatusCode, String) {
        self.launch_in(
            &project.to_string(),
            json!({ "cwd": root.to_str().unwrap() }),
        )
        .await
    }
}

#[tokio::test]
async fn a_launch_with_a_parallel_step_answers_422_when_git_is_not_on_the_path_and_creates_nothing()
{
    let setup = Setup::faked().await;
    setup.git_init();
    setup.write_template("flow", &template_of(&parallel_template()));
    setup.take_git_off_the_path();

    let (status, text) = setup.launch(json!({})).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert!(text.contains("`git` was not found"), "{text}");
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn a_launch_with_a_parallel_step_answers_422_when_the_directory_is_not_a_git_working_tree() {
    // The repository is an empty `.git` directory: no repository to git.
    let setup = Setup::faked().await;
    setup.write_template("flow", &template_of(&parallel_template()));

    let (status, text) = setup.launch(json!({})).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert!(
        text.contains(&format!(
            "directory {} is not a git working tree",
            setup.repo.display()
        )),
        "{text}"
    );
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn a_launch_with_a_parallel_step_answers_422_when_the_project_has_no_repository() {
    let setup = Setup::faked().await;
    let (project, root) = setup.declare_plain_project(&parallel_template());

    let (status, text) = setup.launch_plain(project, &root).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert!(text.contains("no git repository"), "{text}");
    let (_, listed) = setup
        .get(&format!("/api/projects/{project}/workflows"))
        .await;
    assert_eq!(listed, json!([]));
}

#[tokio::test]
async fn a_launch_with_a_parallel_step_in_a_git_repository_with_git_on_the_path_answers_201() {
    let setup = Setup::faked().await;
    setup.git_init();
    setup.write_template("flow", &template_of(&parallel_template()));

    let id = setup.launch_ok(json!({})).await;

    let detail = setup.detail(id).await;
    assert_eq!(row(&detail, "each")["step"]["parallel"], true, "{detail:#}");
}

#[tokio::test]
async fn a_template_without_a_parallel_step_launches_whatever_git_says() {
    // No `git` on the PATH, a directory that is not a working tree (the
    // empty `.git`) and a project with no repository at all.
    let setup = Setup::faked().await;
    setup.take_git_off_the_path();
    let steps = [
        step("spec", ""),
        step("each", "for_each: spec"),
        step("plain", "needs: [spec]"),
    ];
    setup.write_template("flow", &template_of(&steps));
    let (project, root) = setup.declare_plain_project(&steps);

    let (status, text) = setup.launch(json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let (status, text) = setup.launch_plain(project, &root).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
}

impl Setup {
    /// Puts `git` back on the `PATH` `serve` was given.
    fn put_git_back_on_the_path(&self) {
        let real_git = crate::terminal::find_program("git", std::env::var_os("PATH")).unwrap();
        std::os::unix::fs::symlink(real_git, self.git_bin.join("git")).unwrap();
    }

    /// The three things a machine can lose after a launch, one after the
    /// other, each with the message it must answer: `git` off the `PATH`,
    /// the repository gone, the repository broken (an empty `.git`).
    /// `ask` is the request that must be refused each time, with the
    /// Workflow's `detail` unchanged; the machine is put back at the end.
    async fn refused_for_each_git_check<F, Fut>(&self, detail: &Value, ask: F)
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = (StatusCode, String)>,
    {
        let id = detail["id"].as_i64().unwrap();
        let refused = |(status, body): (StatusCode, String), message: &str| {
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
            assert!(body.contains(message), "{body}");
        };

        self.take_git_off_the_path();
        refused(ask().await, "`git` was not found");
        assert_eq!(&self.detail(id).await, detail);
        self.put_git_back_on_the_path();

        std::fs::remove_dir_all(self.repo.join(".git")).unwrap();
        refused(ask().await, "no git repository");
        assert_eq!(&self.detail(id).await, detail);

        std::fs::create_dir(self.repo.join(".git")).unwrap();
        refused(ask().await, "is not a git working tree");
        assert_eq!(&self.detail(id).await, detail);

        self.git_init();
    }

    /// The first step of [`parallel_template`], replying with `items`, then
    /// the parallel step; `marker` is added to the prompt of the first.
    async fn run_parallel(&self, items: &[(&str, &[&str], &str)], marker: &str) -> i64 {
        let reply = self.reply_marker("items", &items_block(items));
        self.run(&[
            step_with("spec", "omp", &format!("do spec {reply} {marker}"), ""),
            step_with("each", "omp", "do each", "for_each: spec\nparallel: true"),
        ])
        .await
    }
}

#[tokio::test]
async fn a_retry_of_a_workflow_with_a_parallel_step_answers_the_same_422s_and_changes_nothing() {
    let setup = Setup::faked().await;
    setup.git_init();
    let (marker, release) = setup.fail_until("spec");
    let id = setup.run_parallel(&[("t1", &[], "do t1")], &marker).await;
    let failed = setup.finished(id).await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    std::fs::write(&release, "").unwrap();

    setup
        .refused_for_each_git_check(&failed, || setup.retry(id, "spec"))
        .await;

    let (status, body) = setup.retry(id, "spec").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
}

#[tokio::test]
async fn a_resume_of_a_workflow_with_a_parallel_step_answers_the_same_422s_and_changes_nothing() {
    let setup = Setup::faked().await;
    setup.git_init();
    let (marker, release) = setup.wait_until("spec");
    let id = setup.run_parallel(&[("t1", &[], "do t1")], &marker).await;
    setup.hanging(1).await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let stopped = setup.stopped(id).await;
    std::fs::write(&release, "").unwrap();

    setup
        .refused_for_each_git_check(&stopped, || setup.resume(id))
        .await;

    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
}

// --- Parallel items run in their own git worktree and are merged when done
// (ticket #168, spec #138).

impl Setup {
    /// Runs `tickets` (replying with `block`), then `implement`, a parallel
    /// step with `repeated_extra` lines after its prompt, once per item,
    /// then `review`. The Workflow is named `parallel run`.
    async fn run_parallel_items(&self, block: &str, repeated_extra: &str) -> i64 {
        self.write_parallel_items_template(block, repeated_extra, "");
        self.launch_ok(json!({ "name": "parallel run" })).await
    }

    /// Writes the template [`Setup::run_parallel_items`] launches;
    /// `tickets_extra` is added to the prompt of its first step.
    fn write_parallel_items_template(
        &self,
        block: &str,
        repeated_extra: &str,
        tickets_extra: &str,
    ) {
        let marker = self.reply_marker("items", block);
        self.write_template(
            "flow",
            &template_of(&[
                step_with(
                    "tickets",
                    "omp",
                    &format!("do tickets {marker} {tickets_extra}"),
                    "",
                ),
                step_with(
                    "implement",
                    "omp",
                    "do implement",
                    &format!("for_each: tickets\nparallel: true\n{repeated_extra}"),
                ),
                step_with("review", "claude-code", "do review", "needs: [implement]"),
            ]),
        );
    }

    /// A path no one wrote yet: a fake whose prompt has
    /// `FAKE_WAIT_UNTIL=<path>` runs until the test writes it.
    fn release_path(&self, name: &str) -> PathBuf {
        self.repo.parent().unwrap().join(format!("release-{name}"))
    }

    /// The worktrees git lists for the repository, the main one included.
    fn worktree_paths(&self) -> Vec<String> {
        self.git(&["worktree", "list", "--porcelain"])
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .map(str::to_string)
            .collect()
    }

    /// The branch checked out in the worktree at `path`.
    fn branch_of_worktree(&self, path: &str) -> Option<String> {
        let listing = self.git(&["worktree", "list", "--porcelain"]);
        let block = listing
            .split("\n\n")
            .find(|block| block.lines().next() == Some(&format!("worktree {path}")))?;
        block
            .lines()
            .find_map(|line| line.strip_prefix("branch refs/heads/"))
            .map(str::to_string)
    }

    /// The local branches whose name starts with `encordia/`.
    fn encordia_branches(&self) -> Vec<String> {
        self.git(&[
            "branch",
            "--list",
            "encordia/*",
            "--format=%(refname:short)",
        ])
        .lines()
        .map(str::to_string)
        .collect()
    }
}

#[tokio::test]
async fn independent_items_of_a_parallel_step_run_at_once_each_in_its_own_worktree_and_are_merged_when_done()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("go");
    let wait = format!("FAKE_WAIT_UNTIL={}", release.display());
    // t3 needs t1 and t2: it starts once both are merged, so its base holds
    // their files. t4 commits nothing and comes last: it has no marker, as
    // the step after the repeated one would take the markers of the last
    // item echoed in its deliverable for its own.
    let block = items_block(&[
        ("t1", &[], &format!("do t1 {wait} FAKE_COMMIT=a.txt:one")),
        ("t2", &[], &format!("do t2 {wait} FAKE_COMMIT=b.txt:two")),
        (
            "t3",
            &["t1", "t2"],
            "do t3 FAKE_COMMIT=c.txt:three FAKE_LIST_FILES",
        ),
        ("t4", &["t3"], "do t4"),
    ]);
    let id = setup.run_parallel_items(&block, "").await;

    // Both independent items run at once, t3 waits for them, each item
    // in a worktree of its own under the worktree root, on its own branch.
    let running = setup
        .wait_for(id, "t1 and t2 to run", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "running"
                && maybe_item(detail, "implement", "t2")["status"] == "running"
        })
        .await;
    assert_eq!(
        item_statuses(&running, "implement"),
        ["running", "running", "pending", "pending"]
    );
    let root = setup.worktrees.join(id.to_string());
    let mut worktrees = setup.worktree_paths();
    worktrees.sort();
    let main = setup.repo.to_str().unwrap().to_string();
    let expected = |item: &str| root.join(item).to_str().unwrap().to_string();
    let mut want = vec![main.clone(), expected("t1"), expected("t2")];
    want.sort();
    assert_eq!(worktrees, want);
    for item in ["t1", "t2"] {
        assert_eq!(
            setup.branch_of_worktree(&expected(item)),
            Some(format!("encordia/{id}/{item}"))
        );
    }
    // The item rows say where each item works, the user's way to open it
    // when a merge fails; an item that has not started has neither.
    for item in ["t1", "t2"] {
        let row = item_row(&running, "implement", item);
        assert_eq!(row["worktree"], expected(item), "{row:#}");
        assert_eq!(row["branch"], format!("encordia/{id}/{item}"), "{row:#}");
        assert!(row.get("merge").is_some_and(Value::is_null), "{row:#}");
    }
    for item in ["t3", "t4"] {
        let row = item_row(&running, "implement", item);
        assert!(row.get("worktree").is_some_and(Value::is_null), "{row:#}");
        assert!(row.get("branch").is_some_and(Value::is_null), "{row:#}");
    }

    std::fs::write(&release, "").unwrap();
    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "done", "done", "done"]
    );
    for item in ["t1", "t2", "t3", "t4"] {
        // The session ran in its worktree and was told so, just before its
        // own section.
        let text = item_row(&detail, "implement", item)["deliverable"]
            .as_str()
            .unwrap();
        assert!(
            text.contains(&format!("\ncwd:{}\n", expected(item))),
            "{text}"
        );
        let branch = format!("`encordia/{id}/{item}`");
        let told = text.find(&branch).unwrap_or_else(|| panic!("{text}"));
        let section = text.find(&format!("## Item {item}")).unwrap();
        assert!(told < section, "{text}");
        assert_eq!(text.matches("## Item ").count(), 1, "{text}");
    }
    // t3's base held what t1 and t2 committed.
    let t3 = item_row(&detail, "implement", "t3")["deliverable"]
        .as_str()
        .unwrap();
    let files = t3.rsplit("files: ").next().unwrap();
    for file in ["README", "a.txt", "b.txt", "c.txt"] {
        assert!(files.split_whitespace().any(|f| f == file), "{files}");
    }

    // The Workflow's directory has one `--no-ff` merge per item with a
    // commit (t4 has none), t3's after the two it needed, and no worktree or
    // `encordia/` branch is left.
    let merges = setup.git(&[
        "log",
        "--merges",
        "--first-parent",
        "--format=%s",
        "--reverse",
    ]);
    let merges: Vec<&str> = merges.lines().collect();
    assert_eq!(merges.len(), 3, "{merges:?}");
    assert_eq!(
        merges[2],
        "Merge item t3 of step implement (encordia workflow parallel run)"
    );
    let mut first_two = merges[..2].to_vec();
    first_two.sort();
    assert_eq!(
        first_two,
        [
            "Merge item t1 of step implement (encordia workflow parallel run)",
            "Merge item t2 of step implement (encordia workflow parallel run)",
        ]
    );
    for file in ["a.txt", "b.txt", "c.txt"] {
        assert!(setup.repo.join(file).is_file(), "{file}");
    }
    assert_eq!(setup.worktree_paths(), [main]);
    assert_eq!(setup.encordia_branches(), Vec::<String>::new());
    assert!(!root.join("t1").exists() && !root.join("t4").exists());

    // Each item row says how it was merged: the merge commit of an item with
    // commits, `nothing` for t4, which committed nothing.
    let commits = setup.git(&["log", "--merges", "--format=%H %s"]);
    for item in ["t1", "t2", "t3"] {
        let subject =
            format!("Merge item {item} of step implement (encordia workflow parallel run)");
        let commit = commits
            .lines()
            .find_map(|line| line.strip_suffix(&format!(" {subject}")))
            .unwrap_or_else(|| panic!("{commits}"));
        assert_eq!(
            item_row(&detail, "implement", item)["merge"],
            json!({ "state": "merged", "commit": commit }),
            "{item}"
        );
    }
    assert_eq!(
        item_row(&detail, "implement", "t4")["merge"],
        json!({ "state": "nothing" })
    );

    // The step after the repeated one received every item's deliverable in
    // run order.
    let expected_deliverable = ["t1", "t2", "t3", "t4"]
        .iter()
        .map(|item| {
            let text = item_row(&detail, "implement", item)["deliverable"]
                .as_str()
                .unwrap();
            format!("#### {item}\n\n{text}")
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    assert!(
        deliverable(&detail, "review")
            .contains(&format!("### implement\n\n{expected_deliverable}"))
    );
}

/// Waits until `done` holds (20 seconds at most): the engine cleans up
/// after the write that ends a Workflow, which [`Setup::finished`] may
/// already see.
async fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn the_worktree_of_the_item_whose_merge_ends_the_workflow_is_removed_too() {
    let setup = Setup::faked().await;
    setup.git_init();
    let main = setup.repo.to_str().unwrap().to_string();
    let branches_gone = |kept: &[String]| setup.encordia_branches() == kept;

    // The parallel step is the last one: its last merge ends the Workflow.
    let id = setup
        .run_parallel(&[("t1", &[], "do t1 FAKE_COMMIT=a.txt:one")], "")
        .await;
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert!(setup.repo.join("a.txt").is_file());
    eventually("t1's branch to go", || branches_gone(&[])).await;
    assert_eq!(setup.worktree_paths(), [main]);

    // Another item failed first: the merge of t2 ends the Workflow
    // `failed`, and t2's worktree and branch go all the same (t1 keeps
    // its own, as any failed item).
    let release = setup.release_path("t2");
    let wait = format!("FAKE_WAIT_UNTIL={}", release.display());
    let id = setup
        .run_parallel(
            &[
                ("t1", &[], "do t1 FAKE_EXIT_3"),
                ("t2", &[], &format!("do t2 {wait} FAKE_COMMIT=b.txt:two")),
            ],
            "",
        )
        .await;
    setup
        .wait_for(id, "t1 to fail", |detail| {
            maybe_item(detail, "each", "t1")["status"] == "failed"
        })
        .await;
    std::fs::write(&release, "").unwrap();
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert_eq!(item_statuses(&detail, "each"), ["failed", "done"]);
    assert!(setup.repo.join("b.txt").is_file());
    let t1_branch = [format!("encordia/{id}/t1")];
    eventually("t2's branch to go", || branches_gone(&t1_branch)).await;
    let t2 = setup.worktrees.join(id.to_string()).join("t2");
    assert!(!t2.exists(), "{}", t2.display());
    let t2 = t2.to_str().unwrap().to_string();
    assert!(
        !setup.worktree_paths().contains(&t2),
        "{:?}",
        setup.worktree_paths()
    );
}

#[tokio::test]
async fn a_gated_parallel_item_is_merged_on_its_approve_not_before_and_a_refuse_resumes_it_in_its_worktree()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=a.txt:one"),
        ("t2", &["t1"], "do t2"),
    ]);
    let id = setup.run_parallel_items(&block, "gate: true").await;
    let waiting = setup
        .wait_for(id, "the gate of t1", |detail| {
            maybe_item(detail, "implement", "t1")["waiting_for"] == "gate"
        })
        .await;
    let worktree = setup.worktrees.join(id.to_string()).join("t1");
    let old = item_row(&waiting, "implement", "t1")["deliverable"].clone();

    // At its gate the item is not merged yet: its commit is on its branch
    // only, its worktree is still there.
    assert!(!setup.repo.join("a.txt").exists());
    assert_eq!(setup.merge_subjects(), Vec::<String>::new());
    assert!(worktree.is_dir());
    assert_eq!(setup.encordia_branches(), [format!("encordia/{id}/t1")]);

    // A Refuse resumes its session in its own worktree.
    let (status, body) = setup
        .refuse_item(id, "implement", "t1", "make it shorter")
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let second = setup
        .wait_for(id, "the reworked deliverable of t1", |detail| {
            let t1 = maybe_item(detail, "implement", "t1");
            t1["waiting_for"] == "gate" && t1["deliverable"] != old
        })
        .await;
    let text = item_row(&second, "implement", "t1")["deliverable"]
        .as_str()
        .unwrap();
    assert!(
        text.contains(&format!("\ncwd:{}\n", worktree.display())),
        "{text}"
    );
    assert_eq!(setup.merge_subjects(), Vec::<String>::new());

    // Approving merges it, then removes its worktree and branch; t2, which
    // needs it, starts once it is merged and its base holds a.txt.
    let (status, body) = setup.approve_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let merged = setup
        .wait_for(id, "the gate of t2", |detail| {
            maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;
    assert_eq!(item_statuses(&merged, "implement"), ["done", "waiting"]);
    assert_eq!(
        setup.merge_subjects(),
        ["Merge item t1 of step implement (encordia workflow parallel run)"]
    );
    assert!(setup.repo.join("a.txt").is_file());
    assert!(!worktree.exists());
    assert_eq!(setup.encordia_branches(), [format!("encordia/{id}/t2")]);

    let (status, body) = setup.approve_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    // t2 committed nothing: no merge for it, and nothing left behind.
    assert_eq!(setup.merge_subjects().len(), 1);
    assert_eq!(setup.worktree_paths().len(), 1);
    assert_eq!(setup.encordia_branches(), Vec::<String>::new());
}

#[tokio::test]
async fn an_item_whose_worktree_cannot_be_created_fails_with_gits_message_and_the_independent_item_goes_on()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    // The first Workflow of the Archive has the id 1: a leftover directory
    // and a branch in the way of t1's worktree, t2 is free.
    let leftover = setup.worktrees.join("1").join("t1");
    std::fs::create_dir_all(&leftover).unwrap();
    std::fs::write(leftover.join("stray"), "").unwrap();
    let id = setup.run_parallel_items(&block, "").await;
    assert_eq!(id, 1);

    let detail = setup.finished(id).await;

    assert_eq!(item_statuses(&detail, "implement"), ["failed", "done"]);
    let failure = item_row(&detail, "implement", "t1")["failure"]
        .as_str()
        .unwrap();
    assert!(failure.contains("already exists"), "{failure}");
    assert_eq!(item_row(&detail, "implement", "t1")["session"], Value::Null);
    assert!(leftover.join("stray").is_file());

    // An existing branch fails the item the same way.
    let setup = Setup::faked().await;
    setup.git_init();
    setup.git(&["branch", "encordia/1/t1"]);
    let id = setup.run_parallel_items(&block, "").await;
    let detail = setup.finished(id).await;
    assert_eq!(item_statuses(&detail, "implement"), ["failed", "done"]);
    let failure = item_row(&detail, "implement", "t1")["failure"]
        .as_str()
        .unwrap();
    assert!(failure.contains("already exists"), "{failure}");
}

#[tokio::test]
async fn the_items_of_a_step_that_is_not_parallel_run_in_the_workflows_directory_with_no_worktree_and_no_instruction()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    let id = setup.run_items(&block, "").await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    for item in ["t1", "t2"] {
        let text = item_row(&detail, "implement", item)["deliverable"]
            .as_str()
            .unwrap();
        assert!(
            text.contains(&format!("\ncwd:{}\n", setup.repo.display())),
            "{text}"
        );
        assert!(!text.contains("worktree"), "{text}");
        // Nothing is merged for an item of a step that is not parallel.
        let row = item_row(&detail, "implement", item);
        assert!(row.get("merge").is_some_and(Value::is_null), "{row:#}");
    }
    assert!(!setup.worktrees.exists());
    assert_eq!(setup.worktree_paths().len(), 1);
    assert_eq!(setup.encordia_branches(), Vec::<String>::new());
}

impl Setup {
    /// The subjects of the merge commits of the repository, oldest first.
    fn merge_subjects(&self) -> Vec<String> {
        self.git(&[
            "log",
            "--merges",
            "--first-parent",
            "--format=%s",
            "--reverse",
        ])
        .lines()
        .map(str::to_string)
        .collect()
    }
}

impl Setup {
    /// The worktree and branch the Archive holds for item `item` of step
    /// `step`, as `(path, branch)`.
    fn stored_worktree(&self, id: i64, step: &str, item: &str) -> Option<(String, String)> {
        let conn = archive::open_read_only(&self.db_path).unwrap();
        let stored = archive::read_workflow(&conn, id).unwrap().unwrap();
        let step = stored.steps.iter().find(|row| row.step_id == step).unwrap();
        let item = step.items.iter().find(|row| row.item_id == item).unwrap();
        item.worktree
            .as_ref()
            .map(|worktree| (worktree.path.clone(), worktree.branch.clone()))
    }
}

#[tokio::test]
async fn an_item_worktree_is_recorded_in_the_archive_and_never_offered_nor_accepted_as_a_directory()
{
    let setup = Setup::faked().await;
    setup.git_init();
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    let id = setup.run_parallel_items(&block, "gate: true").await;
    setup
        .wait_for(id, "the gates of t1 and t2", |detail| {
            maybe_item(detail, "implement", "t1")["waiting_for"] == "gate"
                && maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;
    let worktree = setup.worktrees.join(id.to_string()).join("t1");

    // The Archive keeps where the item works, from its start on.
    assert_eq!(
        setup.stored_worktree(id, "implement", "t1"),
        Some((
            worktree.to_str().unwrap().to_string(),
            format!("encordia/{id}/t1")
        ))
    );

    // Its session ran there and is attached to the project as a session of
    // a worktree, yet the directory list of the Run dialog does not offer it.
    let uri = format!("/api/projects/{}", setup.project_id);
    let (status, project) = setup
        .wait_for_project(&uri, |project| {
            project["sessions"].as_array().is_some_and(|sessions| {
                sessions
                    .iter()
                    .any(|row| row["project"]["worktree"] == "t1")
            })
        })
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(project["worktrees"], json!([]), "{project:#}");

    // A launch there is refused like any directory that is neither the
    // project's root nor one of its worktrees.
    setup.write_template("flow", &template_of(&[step("only", "")]));
    let (status, text) = setup
        .launch(json!({ "cwd": worktree.to_str().unwrap() }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
}

impl Setup {
    /// Polls `GET uri` until `ready` holds for its body (20 seconds at most).
    async fn wait_for_project(
        &self,
        uri: &str,
        ready: impl Fn(&Value) -> bool,
    ) -> (StatusCode, Value) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let (status, body) = self.get(uri).await;
            if ready(&body) {
                return (status, body);
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {uri}: {body:#}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

// --- Merge failures: the item fails and the repository is left as it was
// (ticket #170, spec #138).

#[tokio::test]
async fn an_item_that_ends_with_uncommitted_changes_in_its_worktree_fails_before_its_gate_and_the_others_go_on()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    // t3 needs t1, which fails: it stays pending. t2 is independent.
    let block = items_block(&[
        (
            "t1",
            &[],
            "do t1 FAKE_COMMIT=a.txt:one FAKE_DIRTY=notes.txt:draft",
        ),
        ("t2", &[], "do t2 FAKE_COMMIT=b.txt:two"),
        ("t3", &["t1"], "do t3"),
    ]);
    let id = setup.run_parallel_items(&block, "gate: true").await;

    let detail = setup
        .wait_for(id, "t1 to fail and t2 to wait for its gate", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "failed"
                && maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;

    // t1 failed instead of waiting for its gate, naming the file; its
    // deliverable is kept, shown but not handed on.
    let t1 = item_row(&detail, "implement", "t1");
    let failure = t1["failure"].as_str().unwrap();
    assert!(
        failure.starts_with("uncommitted changes in the item's worktree"),
        "{failure}"
    );
    assert!(failure.contains("notes.txt"), "{failure}");
    assert!(t1["deliverable"].is_string(), "{t1:#}");
    assert_eq!(t1["waiting_for"], Value::Null);
    let worktree = setup.worktrees.join(id.to_string()).join("t1");
    assert!(worktree.join("notes.txt").is_file());
    assert_eq!(setup.merge_subjects(), Vec::<String>::new());
    assert!(!setup.repo.join("a.txt").exists());

    let (status, body) = setup.approve_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["failed", "done", "pending"]
    );
    assert_eq!(
        setup.merge_subjects(),
        ["Merge item t2 of step implement (encordia workflow parallel run)"]
    );
    assert!(worktree.is_dir());
}

#[tokio::test]
async fn an_item_whose_merge_finds_tracked_changes_in_the_workflows_directory_fails_and_touches_nothing()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("go");
    let wait = format!("FAKE_WAIT_UNTIL={}", release.display());
    // t3 needs t1, which fails: it stays pending. t4 commits nothing, so
    // there is nothing to merge for it.
    let block = items_block(&[
        ("t1", &[], &format!("do t1 {wait} FAKE_COMMIT=a.txt:one")),
        ("t2", &[], &format!("do t2 {wait} FAKE_COMMIT=b.txt:two")),
        ("t3", &["t1"], "do t3"),
        ("t4", &[], "do t4"),
    ]);
    let id = setup.run_parallel_items(&block, "").await;
    setup
        .wait_for(id, "t1 and t2 to run", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "running"
                && maybe_item(detail, "implement", "t2")["status"] == "running"
        })
        .await;
    // The user edits a tracked file of the Workflow's directory meanwhile.
    std::fs::write(setup.repo.join("README"), "edited by the user\n").unwrap();
    std::fs::write(setup.repo.join("stray.txt"), "untracked\n").unwrap();
    std::fs::write(&release, "").unwrap();

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["failed", "failed", "pending", "done"]
    );
    for item in ["t1", "t2"] {
        let failure = item_row(&detail, "implement", item)["failure"]
            .as_str()
            .unwrap();
        assert!(
            failure.contains("the workflow's directory has uncommitted changes"),
            "{failure}"
        );
        // The worktree and its branch are kept, with the item's commit.
        assert!(setup.worktrees.join(id.to_string()).join(item).is_dir());
    }
    // Nothing was merged, and the user's edit is as they left it (an
    // untracked file does not stop a merge).
    assert_eq!(setup.merge_subjects(), Vec::<String>::new());
    assert_eq!(setup.git(&["diff", "--name-only"]), "README\n");
    assert_eq!(
        std::fs::read_to_string(setup.repo.join("README")).unwrap(),
        "edited by the user\n"
    );
    assert!(!setup.repo.join("a.txt").exists());
}

#[tokio::test]
async fn an_unresolved_merge_conflict_fails_the_item_aborts_the_merge_and_keeps_its_worktree() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("go");
    let wait = format!("FAKE_WAIT_UNTIL={}", release.display());
    // Both items rewrite README: t1 is merged first, t2 then conflicts. t3
    // needs t2 and stays pending, t4 is independent.
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=README:one"),
        ("t2", &[], &format!("do t2 {wait} FAKE_COMMIT=README:two")),
        ("t3", &["t2"], "do t3"),
        ("t4", &[], "do t4"),
    ]);
    let id = setup.run_parallel_items(&block, "").await;
    setup
        .wait_for(id, "t1 to be merged", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "done"
        })
        .await;
    let head = setup.git(&["rev-parse", "HEAD"]);
    std::fs::write(&release, "").unwrap();

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "failed", "pending", "done"]
    );
    let t2 = item_row(&detail, "implement", "t2");
    // The session did nothing, so the item fails on the commit it was told
    // to merge, the conflicting file kept with the conflict.
    assert_eq!(
        t2["failure"],
        format!("conflict resolution did not merge {}", head.trim())
    );
    assert_eq!(t2["conflict_resolution"]["files"], json!(["README"]));
    assert_eq!(item_row(&detail, "implement", "t2")["merge"], Value::Null);
    // The Workflow's directory is as t1's merge left it: no merge in
    // progress, nothing modified, and t2's worktree is still there with its
    // commit.
    assert_eq!(setup.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(
        setup.git(&["status", "--porcelain", "--untracked-files=no"]),
        ""
    );
    assert!(!setup.repo.join(".git/MERGE_HEAD").exists());
    assert_eq!(
        std::fs::read_to_string(setup.repo.join("README")).unwrap(),
        "one\n"
    );
    let worktree = setup.worktrees.join(id.to_string()).join("t2");
    assert_eq!(
        std::fs::read_to_string(worktree.join("README")).unwrap(),
        "two\n"
    );
    assert_eq!(setup.encordia_branches(), [format!("encordia/{id}/t2")]);
}

#[tokio::test]
async fn a_merge_that_git_refuses_fails_the_item_with_gits_message_and_leaves_the_directory_alone()
{
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("go");
    let wait = format!("FAKE_WAIT_UNTIL={}", release.display());
    let block = items_block(&[
        (
            "t1",
            &[],
            &format!("do t1 {wait} FAKE_COMMIT=notes.txt:one"),
        ),
        ("t2", &[], "do t2"),
    ]);
    let id = setup.run_parallel_items(&block, "").await;
    setup
        .wait_for(id, "t1 to run", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "running"
        })
        .await;
    // An untracked file the merge would overwrite: git refuses to merge.
    std::fs::write(setup.repo.join("notes.txt"), "the user's notes\n").unwrap();
    std::fs::write(&release, "").unwrap();

    let detail = setup.finished(id).await;

    assert_eq!(item_statuses(&detail, "implement"), ["failed", "done"]);
    let failure = item_row(&detail, "implement", "t1")["failure"]
        .as_str()
        .unwrap();
    assert!(failure.contains("notes.txt"), "{failure}");
    assert!(!failure.starts_with("merge conflict"), "{failure}");
    assert_eq!(
        std::fs::read_to_string(setup.repo.join("notes.txt")).unwrap(),
        "the user's notes\n"
    );
    assert_eq!(setup.merge_subjects(), Vec::<String>::new());
    assert!(!setup.repo.join(".git/MERGE_HEAD").exists());
    assert!(setup.worktrees.join(id.to_string()).join("t1").is_dir());
}

#[tokio::test]
async fn an_approve_whose_merge_conflicts_answers_204_and_fails_the_item() {
    let setup = Setup::faked().await;
    setup.git_init();
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=README:one"),
        ("t2", &[], "do t2 FAKE_COMMIT=README:two"),
    ]);
    let id = setup.run_parallel_items(&block, "gate: true").await;
    setup
        .wait_for(id, "the gates of t1 and t2", |detail| {
            maybe_item(detail, "implement", "t1")["waiting_for"] == "gate"
                && maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;

    for item in ["t1", "t2"] {
        let (status, body) = setup.approve_item(id, "implement", item).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }

    let detail = setup.finished(id).await;
    assert_eq!(item_statuses(&detail, "implement"), ["done", "failed"]);
    let failure = item_row(&detail, "implement", "t2")["failure"]
        .as_str()
        .unwrap();
    assert!(
        failure.starts_with("conflict resolution did not merge "),
        "{failure}"
    );
    assert_eq!(setup.merge_subjects().len(), 1);
}

// --- A merge that conflicts is resolved by the item's own session
// (ticket #290, spec #285, ADR 0028).

impl Setup {
    /// Runs a parallel step whose items `t1` and `t2` both rewrite README:
    /// `t1` is merged first, then `t2` (held by [`Setup::release_path`]
    /// `go` until the test writes it, with `t2_markers` after its prompt)
    /// conflicts. `t3` needs `t2` and `t4` is independent. Returns the id
    /// and the Workflow directory's `HEAD` once `t1` and `t4` are merged:
    /// what the resolution is told to merge. `t2` still runs.
    async fn run_conflicting_items(&self, t2_markers: &str, repeated_extra: &str) -> (i64, String) {
        let block = self.conflicting_block(t2_markers);
        let id = self.run_parallel_items(&block, repeated_extra).await;
        let head = self.wait_for_conflicting_items_merged(id, &self.repo).await;
        (id, head)
    }

    /// The items block of [`Setup::run_conflicting_items`].
    fn conflicting_block(&self, t2_markers: &str) -> String {
        let release = self.release_path("go");
        let wait = format!("FAKE_WAIT_UNTIL={}", release.display());
        items_block(&[
            ("t1", &[], "do t1 FAKE_COMMIT=README:one"),
            (
                "t2",
                &[],
                &format!("do t2 {wait} FAKE_COMMIT=README:two {t2_markers}"),
            ),
            ("t3", &["t2"], "do t3"),
            ("t4", &[], "do t4"),
        ])
    }

    /// Waits until `t1` and `t4` of workflow `id` are merged and returns the
    /// `HEAD` of `dir`, the Workflow's directory.
    async fn wait_for_conflicting_items_merged(&self, id: i64, dir: &Path) -> String {
        self.wait_for(id, "t1 and t4 to be merged", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "done"
                && maybe_item(detail, "implement", "t4")["status"] == "done"
        })
        .await;
        self.git_in(dir, &["rev-parse", "HEAD"]).trim().to_string()
    }

    /// Lets the item held by [`Setup::run_conflicting_items`] end.
    fn release_conflicting_item(&self) {
        std::fs::write(self.release_path("go"), "").unwrap();
    }

    /// [`Setup::run_conflicting_items`] with the item released and run to
    /// the end: a Workflow whose `t2` failed, `t3` pending.
    async fn run_failed_resolution(&self, t2_markers: &str) -> (i64, String, Value) {
        let (id, head) = self.run_conflicting_items(t2_markers, "").await;
        self.release_conflicting_item();
        let detail = self.finished(id).await;
        assert_eq!(detail["status"], "failed", "{detail:#}");
        assert_eq!(
            item_statuses(&detail, "implement"),
            ["done", "failed", "pending", "done"]
        );
        (id, head, detail)
    }

    /// What a failed Conflict resolution leaves of `t2`: the conflict it was
    /// told, its worktree and its branch. Returns its failure.
    fn failed_resolution_of_t2(&self, id: i64, head: &str, detail: &Value) -> String {
        let t2 = item_row(detail, "implement", "t2");
        assert_eq!(
            t2["conflict_resolution"],
            json!({"state": "failed", "commit": head, "files": ["README"]}),
            "{t2:#}"
        );
        assert_eq!(t2["merge"], Value::Null, "{t2:#}");
        assert!(self.worktrees.join(id.to_string()).join("t2").is_dir());
        assert_eq!(self.encordia_branches(), [format!("encordia/{id}/t2")]);
        t2["failure"].as_str().unwrap().to_string()
    }
}

#[tokio::test]
async fn a_merge_conflict_is_resolved_by_the_items_own_session_then_merged_and_its_dependants_start()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let (id, head) = setup
        .run_conflicting_items("FAKE_RESOLVE=README:merged FAKE_RESOLVE_COST=0.5", "")
        .await;
    setup.release_conflicting_item();
    let worktree = setup.worktrees.join(id.to_string()).join("t2");

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "done", "done", "done"]
    );
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["failure"], Value::Null, "{t2:#}");
    assert_eq!(t2["merge"]["state"], "merged", "{t2:#}");
    // The resolution is recorded with what it was told to merge, and kept.
    assert_eq!(
        t2["conflict_resolution"],
        json!({"state": "resolved", "commit": head, "files": ["README"]}),
        "{t2:#}"
    );
    // The session resolved in its own worktree and the merge brought it
    // to the Workflow's directory; nothing of it is left.
    assert_eq!(
        std::fs::read_to_string(setup.repo.join("README")).unwrap(),
        "merged\n"
    );
    assert_eq!(
        setup.merge_subjects(),
        [
            "Merge item t1 of step implement (encordia workflow parallel run)",
            "Merge item t2 of step implement (encordia workflow parallel run)"
        ]
    );
    assert!(!worktree.exists());
    assert!(setup.encordia_branches().is_empty());
    // The item was `running` throughout, `resolving` for the conflict.
    assert_eq!(setup.states(id, "implement/t2"), ["running", "resolving"]);
    // Its resolution counts once and its calls are rework.
    let (_, raw) = setup.get(&format!("/api/workflows/{id}")).await;
    let stats = &item_row(&raw, "implement", "t2")["stats"];
    assert_eq!(stats["conflict_resolutions"], 1, "{stats:#}");
    assert_eq!(stats["rework_cost"]["usd"], 0.5, "{stats:#}");
    assert_eq!(stats["failures"], 0, "{stats:#}");
    // The deliverable of the item is the one its first run gave.
    let deliverable = t2["deliverable"].as_str().unwrap();
    assert!(
        !deliverable.contains("Conflict resolution"),
        "{deliverable}"
    );
}

#[tokio::test]
async fn a_resolution_that_exits_non_zero_fails_the_item_keeping_its_worktree_branch_and_conflict()
{
    let setup = Setup::faked().await;
    setup.git_init();
    let (id, head, detail) = setup
        .run_failed_resolution("FAKE_RESOLVE=README:merged FAKE_RESOLVE_EXIT=1")
        .await;

    let failure = setup.failed_resolution_of_t2(id, &head, &detail);

    assert_eq!(failure, "conflict resolution failed: exit code 1");
    // The exit decides before the merge is tried again: t1's merge only.
    assert_eq!(setup.merge_subjects().len(), 1);
    // Its Status history: running, then the resolution, then nothing.
    assert_eq!(setup.states(id, "implement/t2"), ["running", "resolving"]);
}

#[tokio::test]
async fn a_resolution_that_leaves_uncommitted_changes_fails_the_item_with_them() {
    let setup = Setup::faked().await;
    setup.git_init();
    let (id, head, detail) = setup
        .run_failed_resolution("FAKE_RESOLVE_DIRTY=scratch.txt:notes")
        .await;

    let failure = setup.failed_resolution_of_t2(id, &head, &detail);

    assert_eq!(
        failure,
        "uncommitted changes in the item's worktree: scratch.txt"
    );
    let worktree = setup.worktrees.join(id.to_string()).join("t2");
    assert!(worktree.join("scratch.txt").is_file());
}

#[tokio::test]
async fn a_resolution_that_did_not_merge_the_recorded_commit_fails_the_item_instead_of_a_second_conflict()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    // The session exits 0 and does nothing: the merge would conflict again,
    // but the check of the recorded commit comes first.
    let (id, head, detail) = setup.run_failed_resolution("").await;

    let failure = setup.failed_resolution_of_t2(id, &head, &detail);

    assert_eq!(failure, format!("conflict resolution did not merge {head}"));
    // Nothing was merged for it: t1's merge only, the conflict recorded.
    assert_eq!(setup.merge_subjects().len(), 1);
    assert_eq!(setup.states(id, "implement/t2"), ["running", "resolving"]);
}

#[tokio::test]
async fn a_workflow_directory_that_moved_on_during_the_resolution_fails_the_item_on_the_second_conflict()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let hold = setup.release_path("resolution");
    let (id, head) = setup
        .run_conflicting_items(
            &format!(
                "FAKE_RESOLVE=README:merged FAKE_RESOLVE_WAIT_UNTIL={}",
                hold.display()
            ),
            "",
        )
        .await;
    setup.release_conflicting_item();
    setup
        .wait_for(id, "the resolution to run", |detail| {
            maybe_item(detail, "implement", "t2")["conflict_resolution"]["state"] == "running"
        })
        .await;
    // The user commits to README in the Workflow's directory meanwhile.
    std::fs::write(setup.repo.join("README"), "the user's edit\n").unwrap();
    setup.git(&["commit", "--quiet", "-am", "the user's edit"]);
    let moved_on = setup.git(&["rev-parse", "HEAD"]).trim().to_string();
    std::fs::write(&hold, "").unwrap();

    let detail = setup.finished(id).await;

    let failure = setup.failed_resolution_of_t2(id, &head, &detail);
    assert_eq!(
        failure,
        "merge conflict after a conflict resolution: README"
    );
    // Aborted as any conflict: the directory is as the user left it, and the
    // session was not asked a second time.
    assert_eq!(setup.git(&["rev-parse", "HEAD"]).trim(), moved_on);
    assert!(!setup.repo.join(".git/MERGE_HEAD").exists());
    assert_eq!(
        std::fs::read_to_string(setup.repo.join("README")).unwrap(),
        "the user's edit\n"
    );
    assert_eq!(setup.states(id, "implement/t2"), ["running", "resolving"]);
}

#[tokio::test]
async fn a_resolution_that_cannot_start_fails_the_item_with_the_conflict_recorded() {
    let setup = Setup::faked().await;
    setup.git_init();
    let (id, head) = setup.run_conflicting_items("", "").await;
    // oh-my-pi is gone when the engine goes to resume the item's session.
    std::fs::remove_file(setup.repo.parent().unwrap().join("bin").join("omp")).unwrap();
    setup.release_conflicting_item();

    let detail = setup.finished(id).await;

    let failure = setup.failed_resolution_of_t2(id, &head, &detail);
    assert!(
        failure.starts_with("conflict resolution failed: program "),
        "{failure}"
    );
    assert!(failure.ends_with(" not found on PATH"), "{failure}");
}

#[tokio::test]
async fn a_workflow_change_is_sent_when_a_resolution_starts_and_when_it_ends() {
    let setup = Setup::faked().await;
    setup.git_init();
    let hold = setup.release_path("resolution");
    let (id, _) = setup
        .run_conflicting_items(
            &format!(
                "FAKE_RESOLVE=README:merged FAKE_RESOLVE_WAIT_UNTIL={}",
                hold.display()
            ),
            "",
        )
        .await;
    // t2 runs, held: nothing changes until it is released.
    let mut changes = setup.workflows.subscribe();
    let drain = |changes: &mut broadcast::Receiver<crate::workflows::WorkflowChange>| {
        let mut seen = 0;
        while let Ok(change) = changes.try_recv() {
            assert_eq!(change.workflow_id, id);
            seen += 1;
        }
        seen
    };
    assert_eq!(drain(&mut changes), 0);
    setup.release_conflicting_item();
    setup
        .wait_for(id, "the resolution to run", |detail| {
            maybe_item(detail, "implement", "t2")["conflict_resolution"]["state"] == "running"
        })
        .await;
    assert!(drain(&mut changes) >= 1, "no change at the start");

    std::fs::write(&hold, "").unwrap();
    setup.finished(id).await;

    // Announced right after the write the Workflow's status shows.
    let mut ended = drain(&mut changes);
    for _ in 0..50 {
        if ended >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        ended += drain(&mut changes);
    }
    assert!(ended >= 1, "no change at the end");
}

#[tokio::test]
async fn an_item_keeps_its_place_while_its_conflict_is_resolved_and_its_diff_stays_the_one_frozen_before()
 {
    let setup = Setup::faked_limited(1).await;
    setup.git_init();
    let release = setup.release_path("go");
    let resolution_hold = setup.release_path("resolution");
    // One place: t1 runs alone, t2 waits for it. The user commits to README
    // in the Workflow's directory while t1 runs, so t1's merge conflicts.
    let block = items_block(&[
        (
            "t1",
            &[],
            &format!(
                "do t1 {} FAKE_COMMIT=README:one FAKE_RESOLVE=README:merged FAKE_RESOLVE_WAIT_UNTIL={}",
                hold(&release),
                resolution_hold.display()
            ),
        ),
        ("t2", &[], "do t2"),
    ]);
    let id = setup.run_parallel_items(&block, "").await;
    setup
        .wait_for(id, "t1 to run", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "running"
        })
        .await;
    std::fs::write(setup.repo.join("README"), "the user's edit\n").unwrap();
    setup.git(&["commit", "--quiet", "-am", "the user's edit"]);
    std::fs::write(&release, "").unwrap();
    let during = setup
        .wait_for(id, "the resolution to run", |detail| {
            maybe_item(detail, "implement", "t1")["conflict_resolution"]["state"] == "running"
        })
        .await;
    let diff_before = setup.item_diff_of(id, "implement", "t1").await;

    // The item is `running` and holds the only place: t2 stays pending, and
    // the user's Takeover and Retry are refused as for any running item.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let still = setup.detail(id).await;
    assert_eq!(
        item_statuses(&still, "implement"),
        ["running", "pending"],
        "{during:#}"
    );
    let t1 = item_row(&still, "implement", "t1");
    assert_eq!(t1["can_take_over"], false, "{t1:#}");
    assert_eq!(t1["can_retry"], false, "{t1:#}");
    for refused in [
        setup.takeover_item(id, "implement", "t1").await,
        setup.retry_item(id, "implement", "t1").await,
    ] {
        assert_eq!(refused.0, StatusCode::CONFLICT, "{}", refused.1);
    }
    // The diff is the item's own work, frozen, not live during the
    // resolution.
    assert_eq!(diff_before["state"], "frozen", "{diff_before:#}");
    assert_eq!(diff_paths(&diff_before), ["README"], "{diff_before:#}");

    std::fs::write(&resolution_hold, "").unwrap();
    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(item_statuses(&detail, "implement"), ["done", "done"]);
    assert_eq!(
        item_row(&detail, "implement", "t1")["conflict_resolution"]["state"],
        "resolved"
    );
    assert_eq!(setup.item_diff_of(id, "implement", "t1").await, diff_before);
    // t2 went through the queue once t1's place was free, not before.
    assert_eq!(setup.states(id, "implement/t2")[..1], ["queue"]);
}

#[tokio::test]
async fn an_opencode_item_gets_the_instruction_on_its_current_session_and_keeps_its_step_warning() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("go");
    let variant = setup.release_path("variant");
    // t2 falls back on its first run (Effort `low` is no variant) and warns.
    // The variant is accepted once `variant` exists: the resolution's run
    // needs no fallback, so only a Step warning that was left alone survives.
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=README:one"),
        (
            "t2",
            &[],
            &format!(
                "do t2 {} FAKE_COMMIT=README:two FAKE_VARIANT_UNTIL={}",
                hold(&release),
                variant.display()
            ),
        ),
    ]);
    let id = setup.run_opencode_items(&block, true, "").await;
    setup
        .wait_for(id, "t1 merged and t2 warned", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "done"
                && maybe_item(detail, "implement", "t2")["warning"] == fallback_warning("implement")
        })
        .await;
    let head = setup.git(&["rev-parse", "HEAD"]).trim().to_string();
    let session = item_session_id(&setup.detail(id).await, "implement", "t2");
    std::fs::write(&variant, "").unwrap();
    std::fs::write(&release, "").unwrap();

    let detail = setup.finished(id).await;

    // The fake does not resolve: the commit it was told to merge is not
    // merged, which fails the item.
    assert_eq!(detail["status"], "failed", "{detail:#}");
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(
        t2["failure"],
        format!("conflict resolution did not merge {head}")
    );
    assert_eq!(t2["warning"], fallback_warning("implement"), "{t2:#}");
    assert_eq!(item_session_id(&detail, "implement", "t2"), session);
    // The instruction reached that session as its new message.
    let archived = setup
        .opencode_session_holding(&session, "## Conflict resolution")
        .await;
    assert!(archived.contains(&head), "{archived}");
    assert_eq!(t2["earlier_sessions"], json!([]), "{t2:#}");
}

// --- A merge that conflicts after an Approve is resolved without a second
// Gate (ticket #292, spec #285, ADR 0028).

impl Setup {
    /// Runs a gated parallel step whose items `t1` and `t2` both rewrite
    /// README (`t2` with `t2_markers` after its prompt), approves `t1`,
    /// waits for its merge, then approves `t2`: its merge conflicts. Returns
    /// the id, the Workflow directory's `HEAD` at that moment and the
    /// Approve of `t2`, which answered `204`.
    async fn approve_conflicting_gated_item(&self, t2_markers: &str) -> (i64, String) {
        let block = items_block(&[
            ("t1", &[], "do t1 FAKE_COMMIT=README:one"),
            (
                "t2",
                &[],
                &format!("do t2 FAKE_COMMIT=README:two {t2_markers}"),
            ),
        ]);
        let id = self.run_parallel_items(&block, "gate: true").await;
        self.wait_for(id, "the gates of t1 and t2", |detail| {
            maybe_item(detail, "implement", "t1")["waiting_for"] == "gate"
                && maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;
        let (status, body) = self.approve_item(id, "implement", "t1").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        self.wait_for(id, "t1 to be merged", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "done"
        })
        .await;
        let head = self.git(&["rev-parse", "HEAD"]).trim().to_string();
        let (status, body) = self.approve_item(id, "implement", "t2").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        (id, head)
    }
}

#[tokio::test]
async fn an_approved_item_whose_merge_conflicts_is_resolved_with_no_second_gate_and_no_refusal() {
    let setup = Setup::faked().await;
    setup.git_init();
    let (id, head) = setup
        .approve_conflicting_gated_item("FAKE_RESOLVE=README:merged")
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(item_statuses(&detail, "implement"), ["done", "done"]);
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["failure"], Value::Null, "{t2:#}");
    assert_eq!(t2["merge"]["state"], "merged", "{t2:#}");
    assert_eq!(
        t2["conflict_resolution"],
        json!({"state": "resolved", "commit": head, "files": ["README"]}),
        "{t2:#}"
    );
    // The work of both items is in the Workflow's directory.
    // (The review step that follows rewrites README itself: read the file as
    // the merge of `t2` left it.)
    let merge = setup.git(&["log", "--grep=Merge item t2", "--format=%H", "-1"]);
    assert_eq!(
        setup.git(&["show", &format!("{}:README", merge.trim())]),
        "merged\n"
    );
    assert_eq!(setup.merge_subjects().len(), 2);
    assert!(setup.encordia_branches().is_empty());
    // Its Status history: the gate, then the resolution, never a `running`
    // after the gate, so the Approve is no refusal, and no second gate.
    assert_eq!(
        setup.states(id, "implement/t2"),
        ["running", "gate", "resolving"]
    );
    let (_, raw) = setup.get(&format!("/api/workflows/{id}")).await;
    let stats = &item_row(&raw, "implement", "t2")["stats"];
    assert_eq!(stats["gate_refusals"], 0, "{stats:#}");
    assert_eq!(stats["conflict_resolutions"], 1, "{stats:#}");
}

#[tokio::test]
async fn a_resolution_that_fails_after_an_approve_fails_the_item_with_the_usual_reason() {
    let setup = Setup::faked().await;
    setup.git_init();
    let (id, head) = setup
        .approve_conflicting_gated_item("FAKE_RESOLVE=README:merged FAKE_RESOLVE_EXIT=1")
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(item_statuses(&detail, "implement"), ["done", "failed"]);
    let failure = setup.failed_resolution_of_t2(id, &head, &detail);
    assert_eq!(failure, "conflict resolution failed: exit code 1");
    assert_eq!(
        setup.states(id, "implement/t2"),
        ["running", "gate", "resolving"]
    );
    // Only t1 was merged.
    assert_eq!(setup.merge_subjects().len(), 1);
}

#[tokio::test]
async fn a_refused_gate_of_a_gated_item_still_resumes_its_session_with_no_resolution() {
    let setup = Setup::faked().await;
    setup.git_init();
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=README:one"),
        ("t2", &[], "do t2 FAKE_COMMIT=README:two"),
    ]);
    let id = setup.run_parallel_items(&block, "gate: true").await;
    setup
        .wait_for(id, "the gates of t1 and t2", |detail| {
            maybe_item(detail, "implement", "t1")["waiting_for"] == "gate"
                && maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;
    let (status, body) = setup.approve_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup
        .wait_for(id, "t1 to be merged", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "done"
        })
        .await;

    let (status, body) = setup.refuse_item(id, "implement", "t2", "rework it").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // Back at its gate with its session resumed, nothing merged, no
    // conflict recorded: that is a refusal.
    let detail = setup
        .wait_for(id, "t2 to wait for its gate again", |detail| {
            let t2 = maybe_item(detail, "implement", "t2");
            t2["waiting_for"] == "gate" && t2["earlier_sessions"] == json!([])
        })
        .await;
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["conflict_resolution"], Value::Null, "{t2:#}");
    assert_eq!(
        setup.states(id, "implement/t2"),
        ["running", "gate", "running", "gate"]
    );
    let (_, raw) = setup.get(&format!("/api/workflows/{id}")).await;
    assert_eq!(
        item_row(&raw, "implement", "t2")["stats"]["gate_refusals"],
        1
    );
    assert_eq!(setup.merge_subjects().len(), 1);
}

// --- Stop, `serve`'s shutdown, startup stop and Cancel during a Conflict
// resolution (ticket #293, spec #285, ADR 0028, ADR 0021).

impl Setup {
    /// [`Setup::run_conflicting_items`] whose `t2` resolves its conflict
    /// for real, then holds with its work in the worktree: returns the
    /// Workflow's id, the commit it was told to merge, the file that
    /// releases it, the pids of the Source processes that ran so far (its
    /// first run's and the resolution's, still alive) and `t2`'s Step diff,
    /// the one frozen before the failed merge, once the resolution runs.
    async fn run_held_resolution(&self) -> (i64, String, PathBuf, Vec<i32>, Value) {
        let hold = self.release_path("resolution");
        let (id, head) = self
            .run_conflicting_items(
                &format!(
                    "FAKE_RESOLVE=README:merged FAKE_RESOLVE_HOLD_UNTIL={}",
                    hold.display()
                ),
                "",
            )
            .await;
        self.release_conflicting_item();
        self.wait_for(id, "the resolution to run", |detail| {
            maybe_item(detail, "implement", "t2")["conflict_resolution"]["state"] == "running"
        })
        .await;
        let pids = self.hanging(2).await;
        let diff = self.item_diff_of(id, "implement", "t2").await;
        assert_eq!(diff["state"], "frozen", "{diff:#}");
        let patch = diff["files"][0]["patch"].as_str().unwrap();
        assert!(patch.contains("+two"), "{patch}");
        (id, head, hold, pids, diff)
    }

    /// What `t2` is left as after a Stop or a Cancel of its resolution:
    /// `stopped` from `running`, its recorded conflict and its frozen diff
    /// as they were, its worktree and branch kept.
    async fn assert_resolution_left_stopped(&self, id: i64, head: &str, diff: &Value) {
        let detail = self.detail(id).await;
        assert_eq!(
            item_statuses(&detail, "implement"),
            ["done", "stopped", "pending", "done"],
            "{detail:#}"
        );
        let t2 = item_row(&detail, "implement", "t2");
        assert_eq!(
            t2["conflict_resolution"],
            json!({"state": "stopped", "commit": head, "files": ["README"]}),
            "{t2:#}"
        );
        assert_eq!(t2["merge"], Value::Null, "{t2:#}");
        assert!(self.worktrees.join(id.to_string()).join("t2").is_dir());
        assert_eq!(self.encordia_branches(), [format!("encordia/{id}/t2")]);
        assert_eq!(self.item_diff_of(id, "implement", "t2").await, *diff);
    }

    /// What `t2` was doing when it was stopped, as the Archive recorded it.
    fn item_stopped_from(&self, id: i64, item: &str) -> Option<String> {
        let conn = archive::open_read_only(&self.db_path).unwrap();
        conn.query_row(
            "SELECT stopped_from FROM workflow_items WHERE workflow_id = ?1 AND item_id = ?2",
            rusqlite::params![id, item],
            |row| row.get(0),
        )
        .unwrap()
    }
}

#[tokio::test]
async fn a_stop_during_a_resolution_kills_its_process_and_leaves_the_item_stopped_with_its_conflict_and_diff()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let (id, head, _hold, pids, diff) = setup.run_held_resolution().await;
    assert!(is_alive(*pids.last().unwrap()));

    let (status, body) = setup.stop(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // The process is gone when the answer comes.
    assert!(pids.iter().all(|pid| !is_alive(*pid)), "{pids:?}");
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "stopped", "{detail:#}");
    assert_eq!(detail["stop_reason"], "user");
    setup.assert_resolution_left_stopped(id, &head, &diff).await;
    assert_eq!(
        setup.item_stopped_from(id, "t2").as_deref(),
        Some("running")
    );
    // `resolving` ends where `stopped` begins, and nothing else opens.
    let history = setup.history(id, "implement/t2");
    assert_eq!(
        setup.states(id, "implement/t2"),
        ["running", "resolving", "stopped"]
    );
    assert!(history[1].is_followed_by(&history[2]), "{history:?}");
    assert_eq!(history[2].ended_at, None);
    // Nothing starts or changes later, whatever the killed process reports.
    tokio::time::sleep(Duration::from_millis(400)).await;
    setup.assert_resolution_left_stopped(id, &head, &diff).await;
}

#[tokio::test]
async fn a_cancel_during_a_resolution_stops_it_as_a_stop_does_and_changes_nothing_else() {
    let setup = Setup::faked().await;
    setup.git_init();
    let (id, head, _hold, pids, diff) = setup.run_held_resolution().await;

    let (status, body) = setup.cancel(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(pids.iter().all(|pid| !is_alive(*pid)), "{pids:?}");
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "cancelled", "{detail:#}");
    assert_eq!(detail["stop_reason"], "user");
    setup.assert_resolution_left_stopped(id, &head, &diff).await;
    assert_eq!(
        setup.item_stopped_from(id, "t2").as_deref(),
        Some("running")
    );
    // A Cancel opens no `stopped` interval: the `resolving` one is closed.
    let history = setup.history(id, "implement/t2");
    assert_eq!(setup.states(id, "implement/t2"), ["running", "resolving"]);
    assert!(history[1].ended_at.is_some(), "{history:?}");
}

#[tokio::test]
async fn the_engines_shutdown_during_a_resolution_kills_its_process_and_stops_the_item() {
    let mut setup = Setup::faked().await;
    setup.git_init();
    let (id, head, _hold, pids, diff) = setup.run_held_resolution().await;

    setup.shutdown.send(true).unwrap();
    // `serve` returns only once no Source process is left.
    tokio::time::timeout(Duration::from_secs(10), &mut setup.serving)
        .await
        .expect("serve returns within 10 seconds")
        .unwrap()
        .unwrap();

    assert!(pids.iter().all(|pid| !is_alive(*pid)), "{pids:?}");
    let detail = setup.detail(id).await;
    assert_eq!(detail["stop_reason"], "serve", "{detail:#}");
    setup.assert_resolution_left_stopped(id, &head, &diff).await;
    assert_eq!(
        setup.item_stopped_from(id, "t2").as_deref(),
        Some("running")
    );
    assert_eq!(
        setup.states(id, "implement/t2"),
        ["running", "resolving", "stopped"]
    );
}

/// Replaces the repository of the project at `project_id`'s root by a real
/// one with a commit, then records, as a previous `serve` left it, a
/// Workflow whose item `t2` of the parallel step `implement` was resolving
/// its merge conflict: `running`, with its conflict, a `resolving`
/// interval open and the Step diff frozen before the failed merge (`own.txt`).
/// The item's worktree holds another file, `left.txt`, written after its
/// Diff base. Returns the Workflow's id.
fn seed_resolving_item_in_repo(conn: &mut rusqlite::Connection, project_id: i64) -> i64 {
    use encordia_core::execution::{StepStatus, UnitState};
    let root = PathBuf::from(archive::project_root(conn, project_id).unwrap().unwrap());
    let git = |dir: &Path, args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
    };
    std::fs::remove_dir_all(root.join(".git")).unwrap();
    git(&root, &["init", "--quiet"]);
    git(&root, &["config", "user.name", "Test"]);
    git(&root, &["config", "user.email", "test@example.com"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    std::fs::write(root.join("README"), "readme\n").unwrap();
    git(&root, &["add", "README"]);
    git(&root, &["commit", "--quiet", "-m", "initial"]);
    let worktree = root.parent().unwrap().join("item-worktree");
    let branch = "encordia/1/t2";
    git(
        &root,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            branch,
            worktree.to_str().unwrap(),
        ],
    );
    let base = Git::new(std::env::var_os("PATH"))
        .snapshot_tree(&worktree)
        .unwrap();
    std::fs::write(worktree.join("left.txt"), "left\n").unwrap();
    let frozen = "diff --git a/own.txt b/own.txt\nnew file mode 100644\nindex 0000000..8b13789\n--- /dev/null\n+++ b/own.txt\n@@ -0,0 +1 @@\n+own\n";

    let now = "2026-09-20T09:00:00Z".parse().unwrap();
    let steps = [
        step_with("tickets", "omp", "do tickets", ""),
        step_with(
            "implement",
            "omp",
            "do implement",
            "for_each: tickets\nparallel: true",
        ),
    ];
    let id = archive::create_workflow(
        conn,
        &archive::NewWorkflow {
            includes: Default::default(),
            project_id,
            template_name: "flow".to_string(),
            template_text: template_of(&steps),
            name: "left resolving".to_string(),
            cwd: root.display().to_string(),
            workflow_inputs: Default::default(),
            start: None,
            steps: ["tickets", "implement"]
                .map(|step_id| archive::NewWorkflowStep {
                    step_id: step_id.to_string(),
                    source: "omp".to_string(),
                    input: None,
                })
                .to_vec(),
        },
        now,
    )
    .unwrap();
    let update =
        |step: &str, status: StepStatus, item: Option<archive::ItemUpdate>| archive::StepUpdate {
            workflow_id: id,
            step_id: step.to_string(),
            status,
            session_id: None,
            deliverable: None,
            failure: None,
            workflow_ends: false,
            taken_over: false,
            retried: false,
            item,
            diff: archive::DiffUpdate::default(),
            freeze: Vec::new(),
            state: None,
            clears_warning: false,
        };
    let mut planned = update("tickets", StepStatus::Done, None);
    planned.freeze = vec![archive::ItemsToFreeze {
        step_id: "implement".to_string(),
        items: vec![encordia_core::workflow::Item {
            id: "t2".to_string(),
            needs: Vec::new(),
            prompt: "do t2".to_string(),
        }],
    }];
    archive::update_workflow_step(conn, &planned, now).unwrap();
    let mut resolving = update(
        "implement",
        StepStatus::Running,
        Some(archive::ItemUpdate {
            item_id: "t2".to_string(),
            status: StepStatus::Running,
            session_id: None,
            deliverable: None,
            failure: None,
            taken_over: false,
            retried: false,
            worktree: Some(archive::ItemWorktree {
                path: worktree.display().to_string(),
                branch: branch.to_string(),
            }),
            merge: None,
            conflict: Some(archive::ItemConflict {
                commit: "0123456789abcdef0123456789abcdef01234567".to_string(),
                files: vec!["README".to_string()],
            }),
            diff: archive::DiffUpdate {
                base: Some(base),
                diff: Some(frozen.to_string()),
                ..archive::DiffUpdate::default()
            },
        }),
    );
    resolving.state = Some(UnitState::Resolving);
    archive::update_workflow_step(conn, &resolving, now).unwrap();
    id
}

#[tokio::test]
async fn the_startup_stop_of_a_workflow_left_during_a_resolution_stops_the_item_and_keeps_its_diff()
{
    let id = std::cell::Cell::new(0);
    let setup = Setup::faked_after(|conn, project| {
        id.set(seed_resolving_item_in_repo(conn, project));
    })
    .await;
    let id = id.get();

    let stopped = setup.stopped(id).await;

    assert_eq!(stopped["stop_reason"], "serve", "{stopped:#}");
    let t2 = item_row(&stopped, "implement", "t2");
    assert_eq!(t2["status"], "stopped", "{t2:#}");
    assert_eq!(
        t2["conflict_resolution"],
        json!({
            "state": "stopped",
            "commit": "0123456789abcdef0123456789abcdef01234567",
            "files": ["README"]
        }),
        "{t2:#}"
    );
    assert_eq!(
        setup.item_stopped_from(id, "t2").as_deref(),
        Some("running")
    );
    assert_eq!(setup.states(id, "implement/t2"), ["resolving", "stopped"]);
    // The diff is the text frozen before the failed merge, not the
    // worktree as it is now (it holds `left.txt` too).
    let diff = setup.item_diff_of(id, "implement", "t2").await;
    assert_eq!(diff["state"], "frozen", "{diff:#}");
    assert_eq!(diff_paths(&diff), ["own.txt"], "{diff:#}");
}

// --- Resume of an item stopped during its Conflict resolution merges it
// again (ticket #294, spec #285, ADR 0028).

#[tokio::test]
async fn resume_of_an_item_stopped_after_its_session_committed_the_resolution_merges_it_and_is_done()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let (id, head, _hold, _pids, _diff) = setup.run_held_resolution().await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup.stopped(id).await;
    let worktree = setup.worktrees.join(id.to_string()).join("t2");

    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;

    // What the session had committed is merged, not thrown away: no new
    // session, no new worktree.
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "done", "done", "done"]
    );
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["failure"], Value::Null, "{t2:#}");
    assert_eq!(t2["merge"]["state"], "merged", "{t2:#}");
    assert_eq!(t2["earlier_sessions"], json!([]), "{t2:#}");
    assert_eq!(
        t2["conflict_resolution"],
        json!({"state": "resolved", "commit": head, "files": ["README"]}),
        "{t2:#}"
    );
    assert_eq!(
        std::fs::read_to_string(setup.repo.join("README")).unwrap(),
        "merged\n"
    );
    assert_eq!(
        setup.merge_subjects(),
        [
            "Merge item t1 of step implement (encordia workflow parallel run)",
            "Merge item t2 of step implement (encordia workflow parallel run)"
        ]
    );
    assert!(!worktree.exists());
    assert!(setup.encordia_branches().is_empty());
    // Its dependant ran once it was merged.
    assert_eq!(item_row(&detail, "implement", "t3")["status"], "done");
    let (_, raw) = setup.get(&format!("/api/workflows/{id}")).await;
    let stats = &item_row(&raw, "implement", "t2")["stats"];
    assert_eq!(stats["conflict_resolutions"], 1, "{stats:#}");
}

#[tokio::test]
async fn resume_of_an_item_stopped_before_its_session_resolved_starts_a_new_resolution_against_the_current_head()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    // The session holds without resolving anything.
    let hold = setup.release_path("resolution");
    let (id, head) = setup
        .run_conflicting_items(&format!("FAKE_RESOLVE_HOLD_UNTIL={}", hold.display()), "")
        .await;
    setup.release_conflicting_item();
    setup
        .wait_for(id, "the resolution to run", |detail| {
            maybe_item(detail, "implement", "t2")["conflict_resolution"]["state"] == "running"
        })
        .await;
    setup.hanging(2).await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup.stopped(id).await;
    // The user commits to README in the Workflow's directory meanwhile.
    std::fs::write(setup.repo.join("README"), "the user's edit\n").unwrap();
    setup.git(&["commit", "--quiet", "-am", "the user's edit"]);
    let moved_on = setup.git(&["rev-parse", "HEAD"]).trim().to_string();
    assert_ne!(moved_on, head);

    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // The merge conflicts again: a new resolution, against where the
    // directory is now, and the item runs.
    let during = setup
        .wait_for(id, "the new resolution to run", |detail| {
            maybe_item(detail, "implement", "t2")["conflict_resolution"]["state"] == "running"
        })
        .await;
    let t2 = item_row(&during, "implement", "t2");
    assert_eq!(t2["status"], "running", "{t2:#}");
    assert_eq!(
        t2["conflict_resolution"],
        json!({"state": "running", "commit": moved_on, "files": ["README"]}),
        "{t2:#}"
    );
    assert!(!setup.repo.join(".git/MERGE_HEAD").exists());
    assert_eq!(
        setup.states(id, "implement/t2"),
        ["running", "resolving", "stopped", "running", "resolving"]
    );
    let (_, raw) = setup.get(&format!("/api/workflows/{id}")).await;
    let stats = &item_row(&raw, "implement", "t2")["stats"];
    assert_eq!(stats["conflict_resolutions"], 2, "{stats:#}");

    // Not a second attempt: this one that resolves nothing fails the item.
    std::fs::write(&hold, "").unwrap();
    let detail = setup.finished(id).await;
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["status"], "failed", "{t2:#}");
    assert_eq!(
        t2["failure"],
        format!("conflict resolution did not merge {moved_on}"),
        "{t2:#}"
    );
}

#[tokio::test]
async fn resume_answers_422_naming_the_worktree_of_an_item_stopped_during_its_resolution_when_it_is_gone()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let (id, _head, _hold, _pids, _diff) = setup.run_held_resolution().await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let stopped = setup.stopped(id).await;
    let worktree = setup.worktrees.join(id.to_string()).join("t2");
    std::fs::remove_dir_all(&worktree).unwrap();

    let (status, body) = setup.resume(id).await;

    // Never renewed: what the session committed there would be lost.
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body.contains(&format!("directory {} does not exist", worktree.display())),
        "{body}"
    );
    assert_eq!(setup.detail(id).await, stopped);
    assert!(!worktree.exists());
}

// --- Recover a parallel item: Take over, Step done and Retry in a worktree
// (ticket #171, spec #138).

impl Setup {
    /// Runs a parallel step whose item `t2` conflicts with the merge of
    /// `t1` (both rewrite README) and fails on it; `t3`, which needs `t2`,
    /// stays pending. The Workflow is over when it returns, so the engine no
    /// longer holds it. Returns its id.
    async fn run_failed_on_a_conflict(&self) -> i64 {
        let release = self.release_path("go");
        let wait = format!("FAKE_WAIT_UNTIL={}", release.display());
        let block = items_block(&[
            ("t1", &[], "do t1 FAKE_COMMIT=README:one"),
            ("t2", &[], &format!("do t2 {wait} FAKE_COMMIT=README:two")),
            ("t3", &["t2"], "do t3"),
        ]);
        let id = self.run_parallel_items(&block, "").await;
        self.wait_for(id, "t1 to be merged", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "done"
        })
        .await;
        std::fs::write(&release, "").unwrap();
        let failed = self.finished(id).await;
        assert_eq!(failed["status"], "failed", "{failed:#}");
        assert_eq!(
            item_statuses(&failed, "implement"),
            ["done", "failed", "pending"]
        );
        let t2 = item_row(&failed, "implement", "t2");
        assert!(
            t2["failure"]
                .as_str()
                .unwrap()
                .starts_with("conflict resolution did not merge "),
            "{t2:#}"
        );
        assert_eq!(t2["can_take_over"], true, "{t2:#}");
        id
    }

    /// Takes over item `t2` of `implement` and returns its Terminal's id.
    async fn take_over_t2(&self, id: i64) -> String {
        let (status, body) = self.takeover_item(id, "implement", "t2").await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        self.item_running_in(id, "t2", &terminal).await;
        terminal
    }

    /// What the user does in the worktree `worktree` of a conflicting item:
    /// merges the Workflow's branch into it, keeping the item's side of
    /// every conflict.
    fn resolve_conflict_in(&self, worktree: &Path) {
        let branch = self.git(&["rev-parse", "--abbrev-ref", "HEAD"]);
        self.git_in(
            worktree,
            &["merge", "--no-edit", "-X", "ours", branch.trim()],
        );
    }
}

#[tokio::test]
async fn takeover_of_an_item_failed_on_a_conflict_resumes_its_session_in_its_worktree_and_step_done_merges_and_approves_it()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let id = setup.run_failed_on_a_conflict().await;
    let worktree = setup.worktrees.join(id.to_string()).join("t2");
    let failed = setup.detail(id).await;
    let session = item_session_id(&failed, "implement", "t2");

    let terminal = setup.take_over_t2(id).await;

    // The item's own session, resumed where the item works, not in the
    // Workflow's directory. It already holds the Reply of the Conflict
    // resolution that failed.
    setup.type_line(&terminal, "cwd");
    let replies = setup.replies("omp", &session, 3).await;
    assert_eq!(
        replies.last().unwrap(),
        &format!("cwd:{}", worktree.display())
    );
    // The user fixes the conflict in the worktree, then ends the item: its
    // end is its approval and merges it.
    setup.resolve_conflict_in(&worktree);
    setup.say_and_end(id, "t2", &terminal, "the fixed t2").await;
    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "done", "done"]
    );
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["deliverable"], "the fixed t2");
    assert!(t2["taken_over_at"].is_string(), "{t2:#}");
    assert_eq!(
        setup.merge_subjects(),
        [
            "Merge item t1 of step implement (encordia workflow parallel run)",
            "Merge item t2 of step implement (encordia workflow parallel run)",
        ]
    );
    assert_eq!(
        std::fs::read_to_string(setup.repo.join("README")).unwrap(),
        "two\n"
    );
    // Its row says so: the merge commit "Step done" made is HEAD's.
    assert_eq!(
        t2["merge"],
        json!({ "state": "merged", "commit": setup.git(&["rev-parse", "HEAD"]).trim() })
    );
    // The worktree and the branch are gone, t3 ran after the merge.
    assert!(!worktree.exists());
    assert_eq!(setup.worktree_paths().len(), 1);
    assert_eq!(setup.encordia_branches(), Vec::<String>::new());
    setup
        .wait_for(id, "the Terminal to be closed", |detail| {
            item_row(detail, "implement", "t2")["terminal"].is_null()
        })
        .await;
}

#[tokio::test]
async fn step_done_on_an_item_that_cannot_be_merged_answers_409_with_the_reason_and_the_item_keeps_waiting()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let id = setup.run_failed_on_a_conflict().await;
    let worktree = setup.worktrees.join(id.to_string()).join("t2");
    let terminal = setup.take_over_t2(id).await;
    setup.type_line(&terminal, "reply_marked the fixed t2");
    setup.session_file_holds("the fixed t2").await;
    let head = setup.git(&["rev-parse", "HEAD"]);
    let still_waiting = |detail: &Value| {
        let t2 = item_row(detail, "implement", "t2");
        assert_eq!(t2["status"], "waiting", "{t2:#}");
        assert_eq!(t2["waiting_for"], "user", "{t2:#}");
        assert_eq!(t2["terminal"]["id"], terminal.as_str(), "{t2:#}");
        assert_eq!(t2["terminal"]["state"], "running", "{t2:#}");
    };

    // Still conflicting: the files are named, the repository is as it was.
    let (status, body) = setup.done_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.starts_with("merge conflict"), "{body}");
    assert!(body.contains("README"), "{body}");
    still_waiting(&setup.detail(id).await);
    assert_eq!(setup.git(&["rev-parse", "HEAD"]), head);
    assert!(!setup.repo.join(".git/MERGE_HEAD").exists());
    assert_eq!(
        setup.git(&["status", "--porcelain", "--untracked-files=no"]),
        ""
    );

    // Fixed, but the user left a file behind in the worktree.
    setup.resolve_conflict_in(&worktree);
    std::fs::write(worktree.join("scratch.txt"), "notes\n").unwrap();
    let (status, body) = setup.done_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body.starts_with("uncommitted changes in the item's worktree"),
        "{body}"
    );
    assert!(body.contains("scratch.txt"), "{body}");
    still_waiting(&setup.detail(id).await);

    // Committed, but the Workflow's directory has an edit of the user's.
    std::fs::remove_file(worktree.join("scratch.txt")).unwrap();
    std::fs::write(setup.repo.join("README"), "edited by the user\n").unwrap();
    let (status, body) = setup.done_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body.starts_with("the workflow's directory has uncommitted changes"),
        "{body}"
    );
    assert!(body.contains("README"), "{body}");
    still_waiting(&setup.detail(id).await);
    assert_eq!(setup.git(&["rev-parse", "HEAD"]), head);

    // Once the directory is clean again, the same item ends.
    setup.git(&["checkout", "--", "README"]);
    let (status, body) = setup.done_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "done", "done"]
    );
}

// --- Retry and Take over after a failed Conflict resolution (ticket #295,
// spec #285, ADR 0028).

#[tokio::test]
async fn takeover_after_a_failed_resolution_resumes_the_session_in_its_worktree_and_asks_no_second_one()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    // The fake does not resolve: the recorded commit is not merged, which fails.
    let (id, head, failed) = setup.run_failed_resolution("").await;
    let failure = setup.failed_resolution_of_t2(id, &head, &failed);
    assert_eq!(failure, format!("conflict resolution did not merge {head}"));
    let worktree = setup.worktrees.join(id.to_string()).join("t2");
    let session = item_session_id(&failed, "implement", "t2");

    let terminal = setup.take_over_t2(id).await;

    // The item's own session, never a fork, in the worktree it kept.
    let detail = setup.detail(id).await;
    assert_eq!(item_session_id(&detail, "implement", "t2"), session);
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["waiting_for"], "user", "{t2:#}");
    assert!(t2["taken_over_at"].is_string(), "{t2:#}");
    assert_eq!(t2["failure"], failure, "{t2:#}");
    assert_eq!(
        t2["conflict_resolution"],
        json!({"state": "failed", "commit": head, "files": ["README"]}),
        "{t2:#}"
    );
    setup.type_line(&terminal, "cwd");
    let replies = setup.replies("omp", &session, 3).await;
    assert_eq!(
        replies.last().unwrap(),
        &format!("cwd:{}", worktree.display())
    );

    // The conflict is still there: "Step done" refuses, as for any
    // taken-over item, and the session is not asked to resolve it.
    setup.type_line(&terminal, "reply_marked the fixed t2");
    setup.session_file_holds("the fixed t2").await;
    let (status, body) = setup.done_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body, "merge conflict: README");
    let detail = setup.detail(id).await;
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["status"], "waiting", "{t2:#}");
    assert_eq!(t2["waiting_for"], "user", "{t2:#}");
    assert_eq!(t2["conflict_resolution"]["state"], "failed", "{t2:#}");
    let states = setup.states(id, "implement/t2");
    assert_eq!(
        states.iter().filter(|state| *state == "resolving").count(),
        1,
        "{states:?}"
    );
    assert!(worktree.is_dir());
}

#[tokio::test]
async fn retry_after_a_failed_resolution_starts_a_new_session_in_a_new_worktree_and_forgets_the_conflict()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let (id, head, failed) = setup.run_failed_resolution("").await;
    let failure = setup.failed_resolution_of_t2(id, &head, &failed);
    let first = item_session_id(&failed, "implement", "t2");
    let worktree = setup.worktrees.join(id.to_string()).join("t2");
    let branch = format!("encordia/{id}/t2");
    let old_commit = setup.git(&["rev-parse", &branch]).trim().to_string();
    // The failed attempt left a file in its worktree: Retry throws it away.
    std::fs::write(worktree.join("scratch.txt"), "notes\n").unwrap();
    // t2 waits again, so it can be seen running.
    std::fs::remove_file(setup.release_path("go")).unwrap();

    let (status, body) = setup.retry_item(id, "implement", "t2").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup
        .wait_for(id, "t2 to run again", |detail| {
            let t2 = maybe_item(detail, "implement", "t2");
            t2["status"] == "running" && t2["session"]["session_id"] != first.as_str()
        })
        .await;
    let t2 = item_row(&detail, "implement", "t2");
    // The conflict is forgotten, the failed session keeps its reason.
    assert_eq!(t2["conflict_resolution"], Value::Null, "{t2:#}");
    assert_eq!(t2["failure"], Value::Null, "{t2:#}");
    assert_eq!(
        earlier_of(t2),
        [(first.clone(), "retry".to_string(), Some(failure))]
    );
    // A new worktree on a new branch: the failed attempt's work is gone.
    assert!(worktree.is_dir());
    assert!(!worktree.join("scratch.txt").exists());
    assert_eq!(setup.git(&["branch", "--contains", &old_commit]), "");

    std::fs::write(setup.release_path("go"), "").unwrap();
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["conflict_resolution"], Value::Null, "{t2:#}");
    assert_eq!(t2["merge"]["state"], "merged", "{t2:#}");
}

#[tokio::test]
async fn a_new_conflict_after_a_retry_starts_a_new_conflict_resolution() {
    let setup = Setup::faked().await;
    setup.git_init();
    // The first resolution fails: the user commits to README in the
    // Workflow's directory while it waits for `resolution`.
    let hold = setup.release_path("resolution");
    let (id, first_head) = setup
        .run_conflicting_items(
            &format!(
                "FAKE_RESOLVE=README:merged FAKE_RESOLVE_WAIT_UNTIL={}",
                hold.display()
            ),
            "",
        )
        .await;
    setup.release_conflicting_item();
    setup
        .wait_for(id, "the resolution to run", |detail| {
            maybe_item(detail, "implement", "t2")["conflict_resolution"]["state"] == "running"
        })
        .await;
    std::fs::write(setup.repo.join("README"), "the user's edit\n").unwrap();
    setup.git(&["commit", "--quiet", "-am", "the user's edit"]);
    std::fs::write(&hold, "").unwrap();
    let failed = setup.finished(id).await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    let failure = setup.failed_resolution_of_t2(id, &first_head, &failed);
    assert_eq!(
        failure,
        "merge conflict after a conflict resolution: README"
    );

    // Retry: t2 waits again in its new worktree, and the user commits to
    // README once more, so its merge conflicts a second time.
    std::fs::remove_file(setup.release_path("go")).unwrap();
    let (status, body) = setup.retry_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup
        .wait_for(id, "t2 to run again", |detail| {
            maybe_item(detail, "implement", "t2")["status"] == "running"
                && maybe_item(detail, "implement", "t2")["conflict_resolution"].is_null()
        })
        .await;
    std::fs::write(setup.repo.join("README"), "the user's second edit\n").unwrap();
    setup.git(&["commit", "--quiet", "-am", "the user's second edit"]);
    let second_head = setup.git(&["rev-parse", "HEAD"]).trim().to_string();
    assert_ne!(second_head, first_head);
    setup.release_conflicting_item();

    let detail = setup.finished(id).await;

    // A new resolution, told the new commit, and this one worked.
    assert_eq!(detail["status"], "done", "{detail:#}");
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(
        t2["conflict_resolution"],
        json!({"state": "resolved", "commit": second_head, "files": ["README"]}),
        "{t2:#}"
    );
    assert_eq!(t2["merge"]["state"], "merged", "{t2:#}");
    assert_eq!(
        setup.states(id, "implement/t2"),
        ["running", "resolving", "running", "resolving"]
    );
    let (_, raw) = setup.get(&format!("/api/workflows/{id}")).await;
    let stats = &item_row(&raw, "implement", "t2")["stats"];
    assert_eq!(stats["conflict_resolutions"], 2, "{stats:#}");
    assert_eq!(stats["retries"], 1, "{stats:#}");
}

#[tokio::test]
async fn retry_of_a_failed_parallel_item_runs_a_new_session_in_a_new_worktree_from_the_current_base_and_leaves_the_other_items_alone()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let (fail, release) = setup.fail_until("t2");
    let hold = setup.release_path("hold");
    // t2 commits a.txt, then exits non-zero until released. t1 is merged
    // meanwhile, so t2's new base differs from its first one. t4 runs on.
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=b.txt:one"),
        (
            "t2",
            &[],
            &format!("do t2 FAKE_COMMIT=a.txt:old FAKE_LIST_FILES {fail}"),
        ),
        ("t3", &["t2"], "do t3"),
        (
            "t4",
            &[],
            &format!("do t4 FAKE_WAIT_UNTIL={}", hold.display()),
        ),
    ]);
    let id = setup.run_parallel_items(&block, "").await;
    let before = setup
        .wait_for(id, "t1 done, t2 failed and t4 running", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "done"
                && maybe_item(detail, "implement", "t2")["status"] == "failed"
                && maybe_item(detail, "implement", "t4")["status"] == "running"
        })
        .await;
    let first = item_session_id(&before, "implement", "t2");
    let t4_before = item_row(&before, "implement", "t4").clone();
    let branch = format!("encordia/{id}/t2");
    let old_commit = setup.git(&["rev-parse", &branch]);
    let worktree = setup.worktrees.join(id.to_string()).join("t2");
    // The failed attempt left a file in its worktree: Retry throws it away.
    std::fs::write(worktree.join("scratch.txt"), "notes\n").unwrap();
    std::fs::write(&release, "").unwrap();

    let (status, body) = setup.retry_item(id, "implement", "t2").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup
        .wait_for(id, "t2 and t3 to be done", |detail| {
            maybe_item(detail, "implement", "t2")["status"] == "done"
                && maybe_item(detail, "implement", "t3")["status"] == "done"
        })
        .await;
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "done", "done", "running"]
    );
    // A new session, in a worktree started from the base that holds t1.
    let t2 = item_row(&detail, "implement", "t2");
    assert_ne!(item_session_id(&detail, "implement", "t2"), first);
    assert_eq!(
        earlier_of(t2),
        [(first, "retry".to_string(), Some("exit code 3".to_string()))]
    );
    let files = t2["deliverable"].as_str().unwrap();
    assert!(files.contains("b.txt"), "{files}");
    // The failed attempt's commit is on no branch any more, its leftovers
    // are gone, and the new attempt was merged.
    assert_eq!(setup.git(&["branch", "--contains", old_commit.trim()]), "");
    assert!(!setup.repo.join("scratch.txt").exists());
    assert_eq!(
        setup.merge_subjects(),
        [
            "Merge item t1 of step implement (encordia workflow parallel run)",
            "Merge item t2 of step implement (encordia workflow parallel run)",
        ]
    );
    assert!(setup.repo.join("a.txt").is_file());
    assert!(!worktree.exists());
    // The running item is untouched: same session, same worktree.
    assert_eq!(item_row(&detail, "implement", "t4"), &t4_before);
    assert!(setup.worktrees.join(id.to_string()).join("t4").is_dir());
    // t3 is `done` before the engine removes its branch.
    let only_t4 = [format!("encordia/{id}/t4")];
    eventually("t3's branch to go", || setup.encordia_branches() == only_t4).await;

    std::fs::write(&hold, "").unwrap();
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
}

impl Setup {
    /// Like [`Setup::run_interactive_items`] with `parallel: true` on
    /// `implement`, the Workflow named `parallel run`.
    async fn run_interactive_parallel_items(&self, source: &str, block: &str) -> i64 {
        let marker = self.reply_marker("items", block);
        self.write_template(
            "flow",
            &template_of(&[
                step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
                tui_step(
                    "implement",
                    source,
                    "do implement",
                    "for_each: tickets\nparallel: true",
                ),
                step_with("review", "omp", "do review", "needs: [implement]"),
            ]),
        );
        self.launch_ok(json!({ "name": "parallel run" })).await
    }
}

// --- Interactive parallel step: one Terminal per active item (ticket #172,
// spec #138).

#[tokio::test]
async fn an_interactive_parallel_step_opens_one_terminal_per_active_item_each_in_its_worktree_and_step_done_merges_only_its_item()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        setup.git_init();
        let block = items_block(&[
            ("t1", &[], "do t1 FAKE_COMMIT=a.txt:one"),
            ("t2", &[], "do t2 FAKE_COMMIT=b.txt:two"),
        ]);
        let id = setup.run_interactive_parallel_items(source, &block).await;

        // Both items wait for the user at once, each in a Terminal of its
        // own whose working directory is the item's worktree, on its branch.
        let detail = setup
            .wait_for(id, "both items to wait in their Terminals", |detail| {
                ["t1", "t2"].iter().all(|item| {
                    let row = maybe_item(detail, "implement", item);
                    row["status"] == "waiting"
                        && row["terminal"].is_object()
                        && row["session"].is_object()
                })
            })
            .await;
        assert_eq!(
            item_statuses(&detail, "implement"),
            ["waiting", "waiting"],
            "{source}"
        );
        let root = setup.worktrees.join(id.to_string());
        let worktree = |item: &str| root.join(item).to_str().unwrap().to_string();
        let terminal_of = |item: &str| item_terminal_id(&detail, "implement", item);
        assert_ne!(terminal_of("t1"), terminal_of("t2"), "{source}");
        assert_eq!(setup.terminal_count().await, 2, "{source}");
        for item in ["t1", "t2"] {
            let row = item_row(&detail, "implement", item);
            assert_eq!(row["waiting_for"], "user", "{source}: {row:#}");
            assert_eq!(row["terminal"]["state"], "running", "{source}: {row:#}");
            assert_eq!(row["worktree"], worktree(item), "{source}: {row:#}");
            assert_eq!(
                row["branch"],
                format!("encordia/{id}/{item}"),
                "{source}: {row:#}"
            );
            let terminal = setup.terminal(&terminal_of(item)).await;
            assert_eq!(terminal["cwd"], worktree(item), "{source}");
            assert_eq!(
                terminal["workflow"],
                item_link(id, &detail, item),
                "{source}"
            );
            // The session ran there and was told so.
            let session = item_session_id(&detail, "implement", item);
            let replies = setup.replies(source, &session, 1).await;
            let reply = replies.last().unwrap();
            assert!(
                reply.contains(&format!("\ncwd:{}\n", worktree(item))),
                "{source}: {reply}"
            );
            assert!(
                reply.contains(&format!("`encordia/{id}/{item}`")),
                "{source}: {reply}"
            );
        }

        // Ending t1 merges its branch and leaves t2 as it was.
        let t2_before = item_row(&detail, "implement", "t2").clone();
        setup
            .say_and_end(id, "t1", &terminal_of("t1"), "the work of t1")
            .await;
        let detail = setup
            .wait_for(id, "t1 to be done and its Terminal closed", |detail| {
                let t1 = maybe_item(detail, "implement", "t1");
                t1["status"] == "done" && t1["terminal"].is_null()
            })
            .await;
        assert_eq!(
            item_statuses(&detail, "implement"),
            ["done", "waiting"],
            "{source}"
        );
        assert_eq!(
            setup.merge_subjects(),
            ["Merge item t1 of step implement (encordia workflow parallel run)"],
            "{source}"
        );
        assert!(setup.repo.join("a.txt").is_file(), "{source}");
        assert!(!setup.repo.join("b.txt").exists(), "{source}");
        assert!(!root.join("t1").exists(), "{source}");
        assert_eq!(
            setup.encordia_branches(),
            [format!("encordia/{id}/t2")],
            "{source}"
        );
        assert_eq!(item_row(&detail, "implement", "t2"), &t2_before, "{source}");
        assert_eq!(setup.terminal_count().await, 1, "{source}");

        // Reopen terminal resumes t2's session in t2's worktree.
        let session = item_session_id(&detail, "implement", "t2");
        let exited = setup.exit_item_source(id, "t2", source).await;
        assert_eq!(exited, terminal_of("t2"), "{source}");
        let (status, body) = setup.reopen_item(id, "implement", "t2").await;
        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let reopened = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        setup.item_running_in(id, "t2", &reopened).await;
        assert_eq!(
            setup.terminal(&reopened).await["cwd"],
            worktree("t2"),
            "{source}"
        );
        setup.type_line(&reopened, "cwd");
        let replies = setup.replies(source, &session, 2).await;
        assert_eq!(
            replies.last().unwrap(),
            &format!("cwd:{}", worktree("t2")),
            "{source}"
        );

        // Ending t2 merges it, then the step after the repeated one runs.
        setup
            .say_and_end(id, "t2", &reopened, "the work of t2")
            .await;
        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        assert_eq!(
            item_statuses(&detail, "implement"),
            ["done", "done"],
            "{source}"
        );
        assert_eq!(
            setup.merge_subjects(),
            [
                "Merge item t1 of step implement (encordia workflow parallel run)",
                "Merge item t2 of step implement (encordia workflow parallel run)",
            ],
            "{source}"
        );
        assert_eq!(setup.worktree_paths().len(), 1, "{source}");
        assert_eq!(setup.encordia_branches(), Vec::<String>::new(), "{source}");
    }
}

#[tokio::test]
async fn step_done_on_an_interactive_item_whose_merge_conflicts_answers_409_and_resolves_nothing() {
    let setup = Setup::faked().await;
    setup.git_init();
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=README:one"),
        ("t2", &[], "do t2 FAKE_COMMIT=README:two"),
    ]);
    let id = setup.run_interactive_parallel_items("omp", &block).await;
    let detail = setup
        .wait_for(id, "both items to wait in their Terminals", |detail| {
            ["t1", "t2"].iter().all(|item| {
                let row = maybe_item(detail, "implement", item);
                row["status"] == "waiting"
                    && row["terminal"].is_object()
                    && row["session"].is_object()
            })
        })
        .await;
    setup
        .say_and_end(
            id,
            "t1",
            &item_terminal_id(&detail, "implement", "t1"),
            "the work of t1",
        )
        .await;
    setup
        .wait_for(id, "t1 to be merged", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "done"
        })
        .await;
    let terminal = item_terminal_id(&detail, "implement", "t2");
    setup.type_line(&terminal, "reply_marked the work of t2");
    setup.session_file_holds("the work of t2").await;
    let head = setup.git(&["rev-parse", "HEAD"]);

    let (status, body) = setup.done_item(id, "implement", "t2").await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body, "merge conflict: README");
    // The user holds the session: nothing resumed it, nothing was recorded.
    let detail = setup.detail(id).await;
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["status"], "waiting", "{t2:#}");
    assert_eq!(t2["waiting_for"], "user", "{t2:#}");
    assert_eq!(t2["conflict_resolution"], Value::Null, "{t2:#}");
    assert_eq!(setup.states(id, "implement/t2"), ["running", "user"]);
    assert_eq!(setup.git(&["rev-parse", "HEAD"]), head);
}

#[tokio::test]
async fn an_interactive_parallel_item_whose_terminal_cannot_start_fails_with_the_reason_and_leaves_its_dependant_pending()
 {
    // Claude Code is missing, oh-my-pi is faked: the Source is the item's.
    let setup = Setup::with_fakes(false, true).await;
    setup.git_init();
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &["t1"], "do t2")]);
    let id = setup
        .run_interactive_parallel_items("claude-code", &block)
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert_eq!(item_statuses(&detail, "implement"), ["failed", "pending"]);
    let t1 = item_row(&detail, "implement", "t1");
    let failure = t1["failure"].as_str().unwrap();
    assert!(
        failure.contains(MISSING_PROGRAM) && failure.contains("not found"),
        "{failure}"
    );
    assert_eq!(t1["terminal"], Value::Null);
    // Where it was to work is kept, like a failed autonomous item's.
    let worktree = setup.worktrees.join(id.to_string()).join("t1");
    assert_eq!(t1["worktree"], worktree.to_str().unwrap(), "{t1:#}");
    assert_eq!(t1["branch"], format!("encordia/{id}/t1"), "{t1:#}");
    assert_eq!(setup.terminal_count().await, 0);
}

// --- Global limit on parallel items: `serve --max-parallel-items` (ticket
// #173, spec #138).

/// The marker that makes a fake hold its session until the test writes `path`.
fn hold(path: &Path) -> String {
    format!("FAKE_WAIT_UNTIL={}", path.display())
}

/// Lets the engine do what it would do on its own: a test that asserts an
/// item has NOT started waits this long first.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(800)).await;
}

impl Setup {
    /// The Workflow once item `item` of `implement` is `status`.
    async fn item_is(&self, id: i64, item: &str, status: &str) -> Value {
        self.wait_for(id, &format!("item {item} to be {status}"), |detail| {
            maybe_item(detail, "implement", item)["status"] == status
        })
        .await
    }
}

#[tokio::test]
async fn with_a_limit_of_two_three_independent_items_run_two_at_once_and_the_third_starts_when_one_ends()
 {
    let setup = Setup::faked_limited(2).await;
    setup.git_init();
    let (r1, r2, r3) = (
        setup.release_path("t1"),
        setup.release_path("t2"),
        setup.release_path("t3"),
    );
    let block = items_block(&[
        ("t1", &[], &format!("do t1 {}", hold(&r1))),
        ("t2", &[], &format!("do t2 {}", hold(&r2))),
        ("t3", &[], &format!("do t3 {}", hold(&r3))),
    ]);
    let id = setup.run_parallel_items(&block, "").await;

    setup.item_is(id, "t1", "running").await;
    setup.item_is(id, "t2", "running").await;
    settle().await;
    let detail = setup.detail(id).await;
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["running", "running", "pending"]
    );
    assert_eq!(setup.worktree_paths().len(), 3, "main + two items");

    // One ends: the freed place starts the third.
    std::fs::write(&r2, "").unwrap();
    let detail = setup.item_is(id, "t3", "running").await;
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["running", "done", "running"]
    );

    std::fs::write(&r1, "").unwrap();
    std::fs::write(&r3, "").unwrap();
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
}

#[tokio::test]
async fn an_item_waiting_for_its_gate_frees_its_place() {
    let setup = Setup::faked_limited(1).await;
    setup.git_init();
    let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
    let id = setup.run_parallel_items(&block, "gate: true").await;

    // With one place, t2 can only start once t1 waits for its gate.
    let detail = setup
        .wait_for(id, "both items to wait for their gate", |detail| {
            maybe_item(detail, "implement", "t1")["waiting_for"] == "gate"
                && maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;
    assert_eq!(item_statuses(&detail, "implement"), ["waiting", "waiting"]);

    for item in ["t1", "t2"] {
        let (status, body) = setup.approve_item(id, "implement", item).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
}

#[tokio::test]
async fn two_workflows_share_the_limit_and_the_item_ready_first_is_served_first() {
    let setup = Setup::faked_limited(1).await;
    setup.git_init();
    let (a1, a2) = (setup.release_path("x1"), setup.release_path("x2"));
    let first = items_block(&[
        ("x1", &[], &format!("do x1 {}", hold(&a1))),
        ("x2", &[], &format!("do x2 {}", hold(&a2))),
    ]);
    let a = setup.run_parallel_items(&first, "").await;
    setup.item_is(a, "x1", "running").await;

    // The second Workflow's item is ready after A's x2: it queues behind it.
    let second = items_block(&[("y1", &[], "do y1")]);
    let b = setup.run_parallel_items(&second, "").await;
    setup.item_is(b, "y1", "pending").await;
    settle().await;
    assert_eq!(
        item_statuses(&setup.detail(a).await, "implement"),
        ["running", "pending"]
    );
    assert_eq!(
        item_statuses(&setup.detail(b).await, "implement"),
        ["pending"]
    );

    std::fs::write(&a1, "").unwrap();
    setup.item_is(a, "x2", "running").await;
    settle().await;
    assert_eq!(
        item_statuses(&setup.detail(b).await, "implement"),
        ["pending"]
    );

    std::fs::write(&a2, "").unwrap();
    let detail = setup.finished(b).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(setup.finished(a).await["status"], "done");
}

#[tokio::test]
async fn a_user_action_is_never_refused_by_the_limit_and_the_place_it_takes_delays_the_next_start()
{
    let setup = Setup::faked_limited(1).await;
    setup.git_init();
    let release = setup.release_path("t2");
    let block = items_block(&[
        ("t1", &[], "do t1"),
        ("t2", &[], &format!("do t2 {}", hold(&release))),
        ("t3", &[], "do t3"),
    ]);
    let id = setup.run_parallel_items(&block, "gate: true").await;
    // t1 waits for its gate, t2 takes the only place, t3 queues.
    setup
        .wait_for(id, "t1 at its gate and t2 running", |detail| {
            maybe_item(detail, "implement", "t1")["waiting_for"] == "gate"
                && maybe_item(detail, "implement", "t2")["status"] == "running"
        })
        .await;

    // Taking t1 over needs a second place: it is neither refused nor queued.
    let (status, body) = setup.takeover_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    setup.item_running_in(id, "t1", &terminal).await;

    // t2 reaches its gate and frees its place, but t1's Terminal holds one:
    // t3 keeps waiting.
    std::fs::write(&release, "").unwrap();
    setup
        .wait_for(id, "t2 at its gate", |detail| {
            maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;
    settle().await;
    let detail = setup.detail(id).await;
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["waiting", "waiting", "pending"]
    );

    // Ending t1 frees its place: t3 starts.
    setup.say_and_end(id, "t1", &terminal, "t1 fixed").await;
    setup.item_is(id, "t3", "waiting").await;
    for item in ["t2", "t3"] {
        let (status, body) = setup.approve_item(id, "implement", item).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
}

#[tokio::test]
async fn steps_parallel_through_needs_and_items_of_a_one_at_a_time_step_are_not_limited() {
    let setup = Setup::faked_limited(1).await;
    setup.git_init();
    let (p1, s1, s2, s3, q1) = (
        setup.release_path("p1"),
        setup.release_path("s1"),
        setup.release_path("s2"),
        setup.release_path("s3"),
        setup.release_path("q1"),
    );

    // The only place is taken by an item of a parallel step.
    let parallel = items_block(&[("p1", &[], &format!("do p1 {}", hold(&p1)))]);
    let p = setup.run_parallel_items(&parallel, "").await;
    setup.item_is(p, "p1", "running").await;

    // Three steps that do not need each other all run.
    let steps: Vec<String> = [("s1", &s1), ("s2", &s2), ("s3", &s3)]
        .iter()
        .map(|(id, release)| step_with(id, "omp", &format!("do {id} {}", hold(release)), ""))
        .collect();
    let s = setup.run(&steps).await;
    setup
        .wait_for(s, "the three steps to run", |detail| {
            ["s1", "s2", "s3"]
                .iter()
                .all(|id| row(detail, id)["status"] == "running")
        })
        .await;

    // The item of a step that is not parallel runs too.
    let block = items_block(&[("q1", &[], &format!("do q1 {}", hold(&q1)))]);
    let marker = setup.reply_marker("items-q", &block);
    setup.write_template(
        "flow",
        &template_of(&[
            step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
            step_with("implement", "omp", "do implement", "for_each: tickets"),
        ]),
    );
    let q = setup.launch_ok(json!({})).await;
    setup.item_is(q, "q1", "running").await;

    for release in [&p1, &s1, &s2, &s3, &q1] {
        std::fs::write(release, "").unwrap();
    }
    for id in [p, s, q] {
        assert_eq!(setup.finished(id).await["status"], "done");
    }
}

// --- Stop and Resume of parallel items, and a worktree that is gone (ticket
// #174, spec #138).

impl Setup {
    /// The Workflow once item `item` of `implement` runs a session that is
    /// not `not_session` (it has been named: oh-my-pi prints its id late).
    async fn item_runs_a_session_other_than(
        &self,
        id: i64,
        item: &str,
        not_session: &str,
    ) -> Value {
        self.wait_for(id, "the item to run a new session", |detail| {
            let row = maybe_item(detail, "implement", item);
            row["status"] == "running"
                && row["session"]["session_id"]
                    .as_str()
                    .is_some_and(|session| session != not_session)
        })
        .await
    }

    /// Commits `file` holding `content` in the working tree `dir`.
    fn commit_in(&self, dir: &Path, file: &str, content: &str) {
        std::fs::write(dir.join(file), content).unwrap();
        self.git_in(dir, &["add", file]);
        self.git_in(dir, &["commit", "--quiet", "-m", &format!("add {file}")]);
    }
}

#[tokio::test]
async fn stop_keeps_the_worktrees_and_resume_runs_a_killed_item_in_a_new_worktree_through_the_limit()
 {
    let setup = Setup::faked_limited(1).await;
    setup.git_init();
    let release = setup.release_path("t1");
    let block = items_block(&[
        (
            "t1",
            &[],
            &format!(
                "do t1 {} FAKE_COMMIT=a.txt:one FAKE_LIST_FILES",
                hold(&release)
            ),
        ),
        ("t2", &[], "do t2"),
    ]);
    let id = setup.run_parallel_items(&block, "").await;
    let running = setup
        .wait_for(id, "t1 to run with its session", |detail| {
            let t1 = maybe_item(detail, "implement", "t1");
            t1["status"] == "running" && t1["session"].is_object()
        })
        .await;
    let killed = item_session_id(&running, "implement", "t1");
    let pids = setup.hanging(1).await;
    let worktree = setup.worktrees.join(id.to_string()).join("t1");
    let branch = format!("encordia/{id}/t1");
    // The attempt the Stop kills had committed some work.
    setup.commit_in(&worktree, "wip.txt", "wip\n");
    let old_commit = setup.git(&["rev-parse", &branch]).trim().to_string();

    let (status, body) = setup.stop(id).await;

    // The process is gone; the worktree and its branch stay for the Resume.
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let stopped = setup.stopped(id).await;
    assert_eq!(item_statuses(&stopped, "implement"), ["stopped", "pending"]);
    for pid in pids {
        setup.wait_gone(pid).await;
    }
    assert!(worktree.join("wip.txt").is_file());
    assert_eq!(setup.worktree_paths().len(), 2);
    assert_eq!(setup.encordia_branches(), [branch.as_str()]);
    let t1 = item_row(&stopped, "implement", "t1");
    assert_eq!(t1["worktree"], worktree.to_str().unwrap());
    assert_eq!(t1["branch"], branch.as_str());

    // The Workflow's directory moves on while it is stopped.
    setup.commit_in(&setup.repo, "base.txt", "base\n");

    let (status, body) = setup.resume(id).await;

    // The killed item runs again in a new session, in a new worktree started
    // from the current `HEAD`: the old commit is on no branch any more. The
    // item that was never started waits for a place, the one t1 takes.
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup
        .item_runs_a_session_other_than(id, "t1", &killed)
        .await;
    settle().await;
    let resumed = setup.detail(id).await;
    assert_eq!(item_statuses(&resumed, "implement"), ["running", "pending"]);
    let t1 = item_row(&resumed, "implement", "t1");
    assert_eq!(t1["worktree"], worktree.to_str().unwrap());
    assert_eq!(t1["branch"], branch.as_str());
    assert_eq!(
        earlier_of(t1),
        [(killed.clone(), "resume".to_string(), None)]
    );
    assert!(!worktree.join("wip.txt").exists());
    assert!(worktree.join("base.txt").is_file());
    assert_ne!(setup.git(&["rev-parse", &branch]).trim(), old_commit);
    assert_eq!(setup.git(&["branch", "--contains", &old_commit]), "");
    assert_eq!(setup.worktree_paths().len(), 2);

    std::fs::write(&release, "").unwrap();
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(item_statuses(&detail, "implement"), ["done", "done"]);
    let files = item_row(&detail, "implement", "t1")["deliverable"]
        .as_str()
        .unwrap();
    assert!(
        files.contains("base.txt") && files.contains("a.txt"),
        "{files}"
    );
    assert!(!files.contains("wip.txt"), "{files}");
    assert_eq!(
        setup.merge_subjects(),
        ["Merge item t1 of step implement (encordia workflow parallel run)"]
    );
    assert_eq!(setup.worktree_paths().len(), 1);
    assert_eq!(setup.encordia_branches(), Vec::<String>::new());
}

#[tokio::test]
async fn resume_puts_a_gate_waiting_item_back_at_its_gate_in_its_kept_worktree() {
    let setup = Setup::faked().await;
    setup.git_init();
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=a.txt:one"),
        ("t2", &[], "do t2"),
    ]);
    let id = setup.run_parallel_items(&block, "gate: true").await;
    let waiting = setup
        .wait_for(id, "both gates", |detail| {
            ["t1", "t2"]
                .iter()
                .all(|item| maybe_item(detail, "implement", item)["waiting_for"] == "gate")
        })
        .await;
    let before = [
        item_row(&waiting, "implement", "t1").clone(),
        item_row(&waiting, "implement", "t2").clone(),
    ];
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let stopped = setup.stopped(id).await;
    assert_eq!(item_statuses(&stopped, "implement"), ["stopped", "stopped"]);
    // Nothing is merged or removed by the Stop.
    assert_eq!(setup.worktree_paths().len(), 3);
    assert_eq!(setup.encordia_branches().len(), 2);
    assert_eq!(setup.merge_subjects(), Vec::<String>::new());

    let (status, body) = setup.resume(id).await;

    // Both wait for their gate again, as they were: same sessions, same
    // deliverables, same worktrees.
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let resumed = setup.detail(id).await;
    assert_eq!(item_statuses(&resumed, "implement"), ["waiting", "waiting"]);
    for (item, before) in ["t1", "t2"].iter().zip(&before) {
        let row = item_row(&resumed, "implement", item);
        assert_eq!(row["waiting_for"], "gate", "{row:#}");
        for field in ["session", "deliverable", "worktree", "branch"] {
            assert_eq!(row[field], before[field], "{item} {field}");
        }
        assert!(earlier_of(row).is_empty(), "{row:#}");
    }
    assert_eq!(setup.worktree_paths().len(), 3);

    // A Refuse resumes t1's session in its kept worktree; Approve merges.
    let worktree = setup.worktrees.join(id.to_string()).join("t1");
    let old = before[0]["deliverable"].clone();
    let (status, body) = setup
        .refuse_item(id, "implement", "t1", "make it shorter")
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let second = setup
        .wait_for(id, "the reworked deliverable of t1", |detail| {
            let t1 = maybe_item(detail, "implement", "t1");
            t1["waiting_for"] == "gate" && t1["deliverable"] != old
        })
        .await;
    let text = item_row(&second, "implement", "t1")["deliverable"]
        .as_str()
        .unwrap();
    assert!(
        text.contains(&format!("\ncwd:{}\n", worktree.display())),
        "{text}"
    );
    for item in ["t1", "t2"] {
        let (status, body) = setup.approve_item(id, "implement", item).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    // t2 committed nothing: only t1 was merged.
    assert_eq!(setup.merge_subjects().len(), 1);
    assert_eq!(setup.worktree_paths().len(), 1);
    assert_eq!(setup.encordia_branches(), Vec::<String>::new());
}

#[tokio::test]
async fn stop_closes_the_terminals_of_parallel_items_and_resume_reopens_them_in_their_worktrees() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        setup.git_init();
        let block = items_block(&[
            ("t1", &[], "do t1 FAKE_COMMIT=a.txt:one"),
            ("t2", &[], "do t2 FAKE_COMMIT=b.txt:two"),
        ]);
        let id = setup.run_interactive_parallel_items(source, &block).await;
        let mut sessions = Vec::new();
        for item in ["t1", "t2"] {
            let detail = setup.waiting_on_item(id, item).await;
            let session = item_session_id(&detail, "implement", item);
            setup.replies(source, &session, 1).await;
            sessions.push(session);
        }
        assert_eq!(setup.terminal_count().await, 2, "{source}");

        let (status, body) = setup.stop(id).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        assert_eq!(setup.terminal_count().await, 0, "{source}");
        assert_eq!(setup.worktree_paths().len(), 3, "{source}");
        assert_eq!(setup.encordia_branches().len(), 2, "{source}");

        let (status, body) = setup.resume(id).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let resumed = setup
            .wait_for(id, "both Terminals to run", |detail| {
                ["t1", "t2"].iter().all(|item| {
                    maybe_item(detail, "implement", item)["terminal"]["state"] == "running"
                })
            })
            .await;
        for (item, session) in ["t1", "t2"].iter().zip(&sessions) {
            assert_eq!(
                &item_session_id(&resumed, "implement", item),
                session,
                "{source}"
            );
            let terminal = item_terminal_id(&resumed, "implement", item);
            let worktree = setup.worktrees.join(id.to_string()).join(item);
            assert_eq!(
                setup.terminal(&terminal).await["cwd"],
                worktree.to_str().unwrap(),
                "{source}"
            );
        }
        for item in ["t1", "t2"] {
            let terminal = item_terminal_id(&resumed, "implement", item);
            setup
                .say_and_end(id, item, &terminal, &format!("the work of {item}"))
                .await;
        }
        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        assert_eq!(setup.merge_subjects().len(), 2, "{source}");
        assert_eq!(setup.worktree_paths().len(), 1, "{source}");
    }
}

#[tokio::test]
async fn refuse_take_over_and_resume_answer_422_naming_a_gate_waiting_items_worktree_that_is_gone()
{
    let setup = Setup::faked().await;
    setup.git_init();
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=a.txt:one"),
        ("t2", &[], "do t2 FAKE_COMMIT=b.txt:two"),
    ]);
    let id = setup.run_parallel_items(&block, "gate: true").await;
    setup
        .wait_for(id, "both gates", |detail| {
            ["t1", "t2"]
                .iter()
                .all(|item| maybe_item(detail, "implement", item)["waiting_for"] == "gate")
        })
        .await;
    let worktree = setup.worktrees.join(id.to_string()).join("t1");
    std::fs::remove_dir_all(&worktree).unwrap();
    let gone = format!("directory {} does not exist", worktree.display());
    let before = setup.detail(id).await;

    // The session would run somewhere else than where its work is.
    let (status, body) = setup.refuse_item(id, "implement", "t1", "redo it").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains(&gone), "{body}");
    let (status, body) = setup.takeover_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains(&gone), "{body}");
    assert_eq!(setup.detail(id).await, before);
    assert_eq!(setup.terminal_count().await, 0);

    // The other item's worktree is there: its Refuse resumes it.
    let (status, body) = setup.refuse_item(id, "implement", "t2", "redo it").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // A Resume that would put the item back at its gate is refused whole.
    setup
        .wait_for(id, "t2 at its gate again", |detail| {
            maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let stopped = setup.stopped(id).await;
    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains(&gone), "{body}");
    assert_eq!(setup.detail(id).await, stopped);
}

#[tokio::test]
async fn reopen_terminal_and_resume_answer_422_naming_an_interactive_items_worktree_that_is_gone() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        setup.git_init();
        let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);
        let id = setup.run_interactive_parallel_items(source, &block).await;
        setup.exit_item_source(id, "t1", source).await;
        let worktree = setup.worktrees.join(id.to_string()).join("t1");
        std::fs::remove_dir_all(&worktree).unwrap();
        let gone = format!("directory {} does not exist", worktree.display());
        // `t2` starts with `t1`: its session and Terminal settle too, or the
        // snapshot below could change for a reason the refusal has nothing to do with.
        setup.waiting_on_item(id, "t2").await;
        let before = setup.detail(id).await;

        let (status, body) = setup.reopen_item(id, "implement", "t1").await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{source}: {body}");
        assert!(body.contains(&gone), "{source}: {body}");
        assert_eq!(setup.detail(id).await, before, "{source}");

        let (status, body) = setup.stop(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        let stopped = setup.stopped(id).await;
        let (status, body) = setup.resume(id).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{source}: {body}");
        assert!(body.contains(&gone), "{source}: {body}");
        assert_eq!(setup.detail(id).await, stopped, "{source}");
        assert_eq!(setup.terminal_count().await, 0, "{source}");
    }
}

#[tokio::test]
async fn resume_runs_a_killed_item_in_a_new_worktree_even_when_its_old_one_is_gone() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("t1");
    // `t2` comes last: the review step reads the marker of the last item.
    let block = items_block(&[
        (
            "t1",
            &[],
            &format!(
                "do t1 {} FAKE_COMMIT=a.txt:one FAKE_LIST_FILES",
                hold(&release)
            ),
        ),
        ("t2", &[], "do t2"),
    ]);
    let id = setup.run_parallel_items(&block, "").await;
    let running = setup
        .wait_for(id, "t1 to run with its session", |detail| {
            let t1 = maybe_item(detail, "implement", "t1");
            t1["status"] == "running" && t1["session"].is_object()
        })
        .await;
    setup.item_is(id, "t2", "done").await;
    let killed = item_session_id(&running, "implement", "t1");
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup.stopped(id).await;
    let worktree = setup.worktrees.join(id.to_string()).join("t1");
    std::fs::remove_dir_all(&worktree).unwrap();
    std::fs::write(&release, "").unwrap();

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup
        .item_runs_a_session_other_than(id, "t1", &killed)
        .await;
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(setup.merge_subjects().len(), 1);
    assert!(setup.repo.join("a.txt").is_file());
    assert_eq!(setup.worktree_paths().len(), 1);
}

// --- A step's diff, from its base to the freeze at its process exit (ticket
// #180, spec #177).

impl Setup {
    /// `GET /api/workflows/{id}/steps/{step}/diff`.
    async fn step_diff(&self, id: i64, step: &str) -> (StatusCode, Value) {
        self.get(&format!("/api/workflows/{id}/steps/{step}/diff"))
            .await
    }

    /// The step's diff, which must answer `200`.
    async fn diff_of(&self, id: i64, step: &str) -> Value {
        let (status, diff) = self.step_diff(id, step).await;
        assert_eq!(status, StatusCode::OK, "{diff:#}");
        diff
    }
}

/// The paths of the files of a diff, sorted.
fn diff_paths(diff: &Value) -> Vec<String> {
    let mut paths: Vec<String> = diff["files"]
        .as_array()
        .unwrap_or_else(|| panic!("no files in {diff:#}"))
        .iter()
        .map(|file| file["path"].as_str().unwrap().to_string())
        .collect();
    paths.sort();
    paths
}

#[tokio::test]
async fn a_running_steps_diff_is_live_then_frozen_once_its_process_exits_and_leaves_out_what_was_there_before()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    // Already in the directory when the step starts: the user's own work.
    std::fs::write(setup.repo.join("before.txt"), "mine\n").unwrap();
    std::fs::write(setup.repo.join("README"), "readme\nedited by me\n").unwrap();
    let release = setup.release_path("work");
    let work = format!(
        "do work {} FAKE_COMMIT=a.txt:one FAKE_DIRTY=b.txt:two",
        hold(&release)
    );
    setup.write_template("flow", &template_of(&[step_with("work", "omp", &work, "")]));
    let id = setup.launch_ok(json!({})).await;
    setup
        .wait_for(id, "the step to run with its session", |detail| {
            let work = row(detail, "work");
            work["status"] == "running" && work["session"].is_object()
        })
        .await;

    // While it runs: live, and only what changed since it started.
    std::fs::write(setup.repo.join("live.txt"), "now\n").unwrap();
    let live = setup.diff_of(id, "work").await;

    assert_eq!(live["state"], "live", "{live:#}");
    assert_eq!(live["reason"], Value::Null, "{live:#}");
    assert_eq!(diff_paths(&live), ["live.txt"], "{live:#}");
    assert_eq!(live["additions"], 1, "{live:#}");
    assert_eq!(live["deletions"], 0, "{live:#}");
    assert_eq!(live["overlaps"], json!([]), "{live:#}");

    // Its process exits: its commit, its uncommitted file and the file
    // written meanwhile are its changes; the user's earlier edits are not.
    std::fs::write(&release, "").unwrap();
    setup.finished(id).await;
    let frozen = setup.diff_of(id, "work").await;

    assert_eq!(frozen["state"], "frozen", "{frozen:#}");
    assert_eq!(
        diff_paths(&frozen),
        ["a.txt", "b.txt", "live.txt"],
        "{frozen:#}"
    );
    let a = frozen["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == "a.txt")
        .unwrap();
    assert_eq!(a["status"], "added", "{a:#}");
    assert!(a["patch"].as_str().unwrap().contains("+one"), "{a:#}");
    assert_eq!(frozen["additions"], 3, "{frozen:#}");

    // Frozen: the Archive holds the text, whatever the directory does next.
    std::fs::write(setup.repo.join("after.txt"), "later\n").unwrap();
    assert_eq!(setup.diff_of(id, "work").await, frozen);
}

#[tokio::test]
async fn a_step_that_has_not_started_has_no_diff_and_says_so() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("first");
    let first = format!("do first {}", hold(&release));
    setup.write_template(
        "flow",
        &template_of(&[
            step_with("first", "omp", &first, ""),
            step_with("second", "omp", "do second", "needs: [first]"),
        ]),
    );
    let id = setup.launch_ok(json!({})).await;
    setup
        .wait_for(id, "the first step to run", |detail| {
            row(detail, "first")["status"] == "running"
        })
        .await;

    let diff = setup.diff_of(id, "second").await;

    assert_eq!(diff["state"], "unavailable", "{diff:#}");
    assert!(
        diff["reason"].as_str().unwrap().contains("not started"),
        "{diff:#}"
    );
    assert_eq!(diff["files"], json!([]), "{diff:#}");
    std::fs::write(&release, "").unwrap();
    setup.finished(id).await;
}

#[tokio::test]
async fn in_a_project_without_a_repository_the_diff_is_unavailable_with_a_reason_and_the_step_still_runs()
 {
    let setup = Setup::faked().await;
    let (project, root) = setup.declare_plain_project(&[step("work", "")]);

    let (status, text) = setup.launch_plain(project, &root).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let id = json_of(&text)["id"].as_i64().unwrap();
    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let diff = setup.diff_of(id, "work").await;
    assert_eq!(diff["state"], "unavailable", "{diff:#}");
    assert!(
        diff["reason"]
            .as_str()
            .unwrap()
            .contains("not a git repository"),
        "{diff:#}"
    );
    assert_eq!(diff["files"], json!([]), "{diff:#}");
}

#[tokio::test]
async fn a_step_that_fails_after_its_process_exited_keeps_the_diff_of_what_it_left() {
    let setup = Setup::faked().await;
    setup.git_init();
    // No marked reply: the step fails with "no deliverable" after it left a file.
    setup.write_template(
        "flow",
        &template_of(&[step_with(
            "work",
            "omp",
            "do work FAKE_UNMARKED FAKE_COMMIT=a.txt:one",
            "",
        )]),
    );
    let id = setup.launch_ok(json!({})).await;

    let detail = setup.finished(id).await;

    assert_eq!(row(&detail, "work")["status"], "failed", "{detail:#}");
    let diff = setup.diff_of(id, "work").await;
    assert_eq!(diff["state"], "frozen", "{diff:#}");
    assert_eq!(diff_paths(&diff), ["a.txt"], "{diff:#}");
}

#[tokio::test]
async fn the_diff_route_answers_404_for_an_unknown_workflow_or_step_and_409_for_a_repeated_step() {
    let setup = Setup::faked().await;
    let steps = [step("tickets", ""), step("each", "for_each: tickets")];
    let id = setup.run(&steps).await;
    setup
        .wait_for(id, "the first step to end", |detail| {
            row(detail, "tickets")["status"] != "pending"
        })
        .await;

    for uri in [
        "/api/workflows/9999/steps/tickets/diff".to_string(),
        "/api/workflows/abc/steps/tickets/diff".to_string(),
        format!("/api/workflows/{id}/steps/nope/diff"),
    ] {
        let (status, _) = setup.get(&uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }
    let (status, text) = setup
        .send("GET", &format!("/api/workflows/{id}/steps/each/diff"), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(
        text.contains("step \"each\" repeats: act on one of its items"),
        "{text}"
    );
}

#[tokio::test]
async fn a_workflow_from_before_the_diff_was_recorded_says_so_and_is_never_recomputed() {
    use encordia_core::execution::StepStatus::Done;
    let ids = std::sync::Arc::new(std::sync::Mutex::new(0));
    let seeded = std::sync::Arc::clone(&ids);
    let setup = Setup::faked_after(move |conn, project| {
        *seeded.lock().unwrap() =
            seed_workflow(conn, project, "old", &[("first", Done)], &[], true);
    })
    .await;
    let id = *ids.lock().unwrap();

    let diff = setup.diff_of(id, "first").await;

    assert_eq!(diff["state"], "unavailable", "{diff:#}");
    assert!(
        diff["reason"]
            .as_str()
            .unwrap()
            .contains("no diff was recorded"),
        "{diff:#}"
    );
    assert_eq!(diff["files"], json!([]), "{diff:#}");
}

// --- A step's diff across gates, Step done, Takeover and Retry (ticket #181,
// spec #177).

#[tokio::test]
async fn a_refused_gate_makes_the_diff_live_again_on_the_same_base_then_frozen_again_and_approve_keeps_it()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        setup.git_init();
        let release = setup.release_path("rework");
        setup.write_template(
            "flow",
            &template_of(&[step_with(
                "draft",
                source,
                "draft FAKE_COMMIT=a.txt:one",
                "gate: true",
            )]),
        );
        let id = setup.launch_ok(json!({})).await;
        setup.waiting(id, "draft").await;

        // At the gate: frozen, what the first attempt left.
        let at_gate = setup.diff_of(id, "draft").await;
        assert_eq!(at_gate["state"], "frozen", "{source}: {at_gate:#}");
        assert_eq!(diff_paths(&at_gate), ["a.txt"], "{source}: {at_gate:#}");

        // Refused: the resumed session works, so the diff is live again, on
        // the same base: the first attempt's change is still in it.
        let comment = format!("rework FAKE_COMMIT=b.txt:two {}", hold(&release));
        let (status, body) = setup.refuse(id, "draft", &comment).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        setup
            .wait_for(id, "the step to run again", |detail| {
                row(detail, "draft")["status"] == "running"
            })
            .await;
        let live = setup.diff_of(id, "draft").await;
        assert_eq!(live["state"], "live", "{source}: {live:#}");
        assert_eq!(live["reason"], Value::Null, "{source}: {live:#}");
        assert_eq!(diff_paths(&live), ["a.txt"], "{source}: {live:#}");

        // Asked again: frozen again, the correction next to the first attempt.
        std::fs::write(&release, "").unwrap();
        setup.waiting(id, "draft").await;
        let again = setup.diff_of(id, "draft").await;
        assert_eq!(again["state"], "frozen", "{source}: {again:#}");
        assert_eq!(
            diff_paths(&again),
            ["a.txt", "b.txt"],
            "{source}: {again:#}"
        );

        // Approve keeps the frozen text, whatever the directory does next.
        let (status, body) = setup.approve(id, "draft").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        setup.finished(id).await;
        std::fs::write(setup.repo.join("after.txt"), "later\n").unwrap();
        assert_eq!(setup.diff_of(id, "draft").await, again, "{source}");
    }
}

#[tokio::test]
async fn a_retry_in_the_workflows_directory_keeps_the_base_so_the_failed_attempts_leftovers_stay_in_the_diff()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let (fail_marker, fixed) = setup.fail_until("work");
    let gate = setup.release_path("retry");
    // The first attempt is not held; the second is, once the test says so.
    std::fs::write(&gate, "").unwrap();
    let work = format!("work FAKE_DIRTY=left.txt:one {fail_marker} {}", hold(&gate));
    let id = setup.run(&[step_with("work", "omp", &work, "")]).await;
    let failed = setup.finished(id).await;
    assert_eq!(row(&failed, "work")["status"], "failed", "{failed:#}");
    let frozen = setup.diff_of(id, "work").await;
    assert_eq!(frozen["state"], "frozen", "{frozen:#}");
    assert_eq!(diff_paths(&frozen), ["left.txt"], "{frozen:#}");

    std::fs::remove_file(&gate).unwrap();
    std::fs::write(&fixed, "").unwrap();
    let (status, body) = setup.retry(id, "work").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // The attempt runs: live on the same base, the leftovers shown.
    setup
        .wait_for(id, "the step to run again", |detail| {
            row(detail, "work")["status"] == "running"
        })
        .await;
    let live = setup.diff_of(id, "work").await;
    assert_eq!(live["state"], "live", "{live:#}");
    assert_eq!(diff_paths(&live), ["left.txt"], "{live:#}");

    std::fs::write(&gate, "").unwrap();
    let done = setup.finished(id).await;
    assert_eq!(row(&done, "work")["status"], "done", "{done:#}");
    let again = setup.diff_of(id, "work").await;
    assert_eq!(again["state"], "frozen", "{again:#}");
    assert_eq!(diff_paths(&again), ["left.txt"], "{again:#}");
}

#[tokio::test]
async fn a_retry_in_the_workflows_directory_of_a_step_with_no_base_records_no_diff() {
    let setup = Setup::faked().await;
    setup.git_init();
    let (fail_marker, fixed) = setup.fail_until("work");
    let work = format!("work FAKE_DIRTY=left.txt:one {fail_marker}");
    let id = setup.run(&[step_with("work", "omp", &work, "")]).await;
    let failed = setup.finished(id).await;
    assert_eq!(row(&failed, "work")["status"], "failed", "{failed:#}");
    // As a Workflow from before schema v10 left it: started with no base.
    {
        let conn = archive::open(&setup.db_path).unwrap();
        conn.execute(
            "UPDATE workflow_steps SET diff_base = NULL, diff = NULL, diff_unavailable = NULL
             WHERE workflow_id = ?1",
            [id],
        )
        .unwrap();
    }

    std::fs::write(&fixed, "").unwrap();
    let (status, body) = setup.retry(id, "work").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let done = setup.finished(id).await;
    assert_eq!(row(&done, "work")["status"], "done", "{done:#}");

    // Never recomputed: the retry alone would hide the failed attempt's
    // leftovers, which a Retry in the Workflow's directory counts.
    let diff = setup.diff_of(id, "work").await;
    assert_eq!(diff["state"], "unavailable", "{diff:#}");
    assert!(
        diff["reason"]
            .as_str()
            .unwrap()
            .contains("no diff was recorded"),
        "{diff:#}"
    );
}

#[tokio::test]
async fn a_takeover_makes_the_diff_live_again_with_the_users_edits_and_step_done_freezes_it() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        setup.git_init();
        let id = setup
            .run(&[step_with(
                "draft",
                source,
                "FAKE_EXIT_LATE FAKE_COMMIT=a.txt:one Write.",
                "",
            )])
            .await;
        let failed = setup.finished(id).await;
        assert_eq!(row(&failed, "draft")["status"], "failed", "{source}");
        let frozen = setup.diff_of(id, "draft").await;
        assert_eq!(frozen["state"], "frozen", "{source}: {frozen:#}");

        let (status, body) = setup.takeover(id, "draft").await;
        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        setup.running_in(id, "draft", &terminal).await;

        // Live again, on the same base: the step's work and the user's own.
        let live = setup.diff_of(id, "draft").await;
        assert_eq!(live["state"], "live", "{source}: {live:#}");
        assert_eq!(diff_paths(&live), ["a.txt"], "{source}: {live:#}");
        std::fs::write(setup.repo.join("mine.txt"), "by hand\n").unwrap();
        let live = setup.diff_of(id, "draft").await;
        assert_eq!(
            diff_paths(&live),
            ["a.txt", "mine.txt"],
            "{source}: {live:#}"
        );

        // Step done freezes it, edits included.
        setup.type_line(&terminal, "reply_marked the finished draft");
        setup.session_file_holds("the finished draft").await;
        let (status, body) = setup.done(id, "draft").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        setup.finished(id).await;
        let ended = setup.diff_of(id, "draft").await;
        assert_eq!(ended["state"], "frozen", "{source}: {ended:#}");
        assert_eq!(
            diff_paths(&ended),
            ["a.txt", "mine.txt"],
            "{source}: {ended:#}"
        );
        std::fs::write(setup.repo.join("after.txt"), "later\n").unwrap();
        assert_eq!(setup.diff_of(id, "draft").await, ended, "{source}");
    }
}

#[tokio::test]
async fn an_interactive_steps_diff_is_live_while_its_terminal_is_open_and_frozen_at_step_done_and_a_refused_step_done_leaves_it_live()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        setup.git_init();
        // The user's work in progress, there before the step opens its Terminal.
        std::fs::write(setup.repo.join("before.txt"), "mine\n").unwrap();
        let prompt = "FAKE_NO_REPLY FAKE_COMMIT=a.txt:one talk";
        let id = setup.run(&[tui_step("talk", source, prompt, "")]).await;
        let detail = setup.in_step_terminal(id, "talk").await;
        let terminal = terminal_id(&detail, "talk");
        setup.session_file_holds(prompt).await;

        // Live whether its agent works (Claude Code's, which never hands
        // back here) or waits.
        let live = setup.diff_of(id, "talk").await;
        assert_eq!(live["state"], "live", "{source}: {live:#}");
        assert_eq!(diff_paths(&live), ["a.txt"], "{source}: {live:#}");
        std::fs::write(setup.repo.join("mine.txt"), "typed\n").unwrap();

        // Step done is refused (no Marked reply yet): nothing is written, the
        // diff stays live.
        let (status, body) = setup.done(id, "talk").await;
        assert_eq!(status, StatusCode::CONFLICT, "{source}: {body}");
        let still = setup.diff_of(id, "talk").await;
        assert_eq!(still["state"], "live", "{source}: {still:#}");
        assert_eq!(
            diff_paths(&still),
            ["a.txt", "mine.txt"],
            "{source}: {still:#}"
        );

        setup.type_line(&terminal, "reply_marked now it ends");
        setup.session_file_holds("now it ends").await;
        let (status, body) = setup.done(id, "talk").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        setup.finished(id).await;
        let ended = setup.diff_of(id, "talk").await;
        assert_eq!(ended["state"], "frozen", "{source}: {ended:#}");
        assert_eq!(
            diff_paths(&ended),
            ["a.txt", "mine.txt"],
            "{source}: {ended:#}"
        );
        std::fs::write(setup.repo.join("after.txt"), "later\n").unwrap();
        assert_eq!(setup.diff_of(id, "talk").await, ended, "{source}");
    }
}

// --- A step's diff at Stop, `serve`'s shutdown, the startup stop and Resume
// (ticket #182, spec #177).

/// The file `path` of `diff`.
fn diff_file<'a>(diff: &'a Value, path: &str) -> &'a Value {
    diff["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == path)
        .unwrap_or_else(|| panic!("no {path} in {diff:#}"))
}

#[tokio::test]
async fn stop_freezes_the_diff_of_a_running_step_and_the_frozen_diff_stays_readable() {
    let setup = Setup::faked().await;
    setup.git_init();
    // Already in the directory when the step starts: not the step's.
    std::fs::write(setup.repo.join("before.txt"), "mine\n").unwrap();
    let release = setup.release_path("work");
    let work = format!("do work {}", hold(&release));
    setup.write_template("flow", &template_of(&[step_with("work", "omp", &work, "")]));
    let id = setup.launch_ok(json!({})).await;
    setup
        .wait_for(id, "the step to run with its session", |detail| {
            let work = row(detail, "work");
            work["status"] == "running" && work["session"].is_object()
        })
        .await;
    std::fs::write(setup.repo.join("left.txt"), "left\n").unwrap();
    assert_eq!(setup.diff_of(id, "work").await["state"], "live");

    let (status, body) = setup.stop(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let frozen = setup.diff_of(id, "work").await;
    assert_eq!(frozen["state"], "frozen", "{frozen:#}");
    assert_eq!(diff_paths(&frozen), ["left.txt"], "{frozen:#}");
    assert!(
        diff_file(&frozen, "left.txt")["patch"]
            .as_str()
            .unwrap()
            .contains("+left"),
        "{frozen:#}"
    );
    // Whatever the directory does next, the Archive's text is read.
    std::fs::write(setup.repo.join("after.txt"), "later\n").unwrap();
    assert_eq!(setup.diff_of(id, "work").await, frozen);
}

#[tokio::test]
async fn stop_freezes_the_diff_of_a_step_waiting_for_the_user_and_keeps_the_text_of_one_waiting_for_its_gate()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let id = setup
        .run(&[
            step_with(
                "draft",
                "omp",
                "Write. FAKE_DIRTY=draft.txt:one",
                "gate: true",
            ),
            tui_step("talk", "omp", "Talk it over.", ""),
        ])
        .await;
    setup.waiting_with_terminal(id, "talk").await;
    setup.waiting(id, "draft").await;
    let at_the_gate = setup.diff_of(id, "draft").await;
    assert_eq!(at_the_gate["state"], "frozen", "{at_the_gate:#}");
    assert_eq!(diff_paths(&at_the_gate), ["draft.txt"], "{at_the_gate:#}");
    // The user works in the Terminal's directory before the stop.
    std::fs::write(setup.repo.join("typed.txt"), "typed\n").unwrap();
    assert_eq!(setup.diff_of(id, "talk").await["state"], "live");

    let (status, body) = setup.stop(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let talk = setup.diff_of(id, "talk").await;
    assert_eq!(talk["state"], "frozen", "{talk:#}");
    assert!(
        diff_paths(&talk).contains(&"typed.txt".to_string()),
        "{talk:#}"
    );
    // The step waiting for its gate was frozen at its exit: it keeps that
    // text, without what came after.
    assert_eq!(setup.diff_of(id, "draft").await, at_the_gate);
}

/// Replaces the repository of the project at `project_id`'s root by a real
/// one with a commit, then records, as a previous `serve` left it, a
/// Workflow of one step `work` that is `running` in it with the Diff base
/// `base` (the tree of the directory when none is given); a file is left in
/// the directory after the base. Returns the Workflow's id.
fn seed_running_step_in_repo(
    conn: &mut rusqlite::Connection,
    project_id: i64,
    base: Option<&str>,
) -> i64 {
    use encordia_core::execution::StepStatus;
    let root = PathBuf::from(archive::project_root(conn, project_id).unwrap().unwrap());
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
    };
    std::fs::remove_dir_all(root.join(".git")).unwrap();
    git(&["init", "--quiet"]);
    std::fs::write(root.join("README"), "readme\n").unwrap();
    git(&["add", "README"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "-m",
        "initial",
    ]);
    let base = match base {
        Some(base) => base.to_string(),
        None => Git::new(std::env::var_os("PATH"))
            .snapshot_tree(&root)
            .unwrap(),
    };
    std::fs::write(root.join("left.txt"), "left\n").unwrap();
    let now = "2026-09-20T09:00:00Z".parse().unwrap();
    let id = archive::create_workflow(
        conn,
        &archive::NewWorkflow {
            includes: Default::default(),
            project_id,
            template_name: "flow".to_string(),
            template_text: template_of(&[step_with("work", "omp", "do it", "")]),
            name: "left behind".to_string(),
            cwd: root.display().to_string(),
            workflow_inputs: Default::default(),
            start: None,
            steps: vec![archive::NewWorkflowStep {
                step_id: "work".to_string(),
                source: "omp".to_string(),
                input: None,
            }],
        },
        now,
    )
    .unwrap();
    archive::update_workflow_step(
        conn,
        &archive::StepUpdate {
            workflow_id: id,
            step_id: "work".to_string(),
            status: StepStatus::Running,
            session_id: None,
            deliverable: None,
            failure: None,
            workflow_ends: false,
            taken_over: false,
            retried: false,
            item: None,
            diff: archive::DiffUpdate {
                base: Some(base),
                ..archive::DiffUpdate::default()
            },
            freeze: Vec::new(),
            state: None,
            clears_warning: false,
        },
        now,
    )
    .unwrap();
    id
}

#[tokio::test]
async fn the_startup_stop_freezes_the_diff_of_a_step_left_running_with_the_directory_as_it_is_then()
{
    let id = std::cell::Cell::new(0);
    let setup = Setup::faked_after(|conn, project| {
        id.set(seed_running_step_in_repo(conn, project, None));
    })
    .await;
    let id = id.get();

    let stopped = setup.stopped(id).await;

    assert_eq!(stopped["stop_reason"], "serve", "{stopped:#}");
    assert_eq!(row(&stopped, "work")["status"], "stopped", "{stopped:#}");
    let diff = setup.diff_of(id, "work").await;
    assert_eq!(diff["state"], "frozen", "{diff:#}");
    assert_eq!(diff_paths(&diff), ["left.txt"], "{diff:#}");
}

#[tokio::test]
async fn a_freeze_that_cannot_read_its_base_records_why_and_the_workflow_still_stops() {
    let id = std::cell::Cell::new(0);
    let setup = Setup::faked_after(|conn, project| {
        // A tree the repository never held, as a pruned base is.
        let pruned = "0123456789abcdef0123456789abcdef01234567";
        id.set(seed_running_step_in_repo(conn, project, Some(pruned)));
    })
    .await;
    let id = id.get();

    let stopped = setup.stopped(id).await;

    assert_eq!(stopped["stop_reason"], "serve", "{stopped:#}");
    assert_eq!(row(&stopped, "work")["status"], "stopped", "{stopped:#}");
    let diff = setup.diff_of(id, "work").await;
    assert_eq!(diff["state"], "unavailable", "{diff:#}");
    let reason = diff["reason"].as_str().unwrap();
    assert!(!reason.contains("no diff was recorded"), "{diff:#}");
    assert!(reason.contains("0123456789abcdef"), "{diff:#}");
    assert_eq!(diff["files"], json!([]), "{diff:#}");
}

#[tokio::test]
async fn resume_of_a_killed_step_makes_its_diff_live_again_on_the_same_base_and_it_freezes_again_at_its_exit()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("work");
    let work = format!("do work {}", hold(&release));
    setup.write_template("flow", &template_of(&[step_with("work", "omp", &work, "")]));
    let id = setup.launch_ok(json!({})).await;
    setup
        .wait_for(id, "the step to run with its session", |detail| {
            let work = row(detail, "work");
            work["status"] == "running" && work["session"].is_object()
        })
        .await;
    std::fs::write(setup.repo.join("first.txt"), "first\n").unwrap();
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(setup.diff_of(id, "work").await["state"], "frozen");

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    std::fs::write(setup.repo.join("second.txt"), "second\n").unwrap();
    // Live, on the base of the first run: its leftover is still the step's.
    let live = setup.diff_of(id, "work").await;
    assert_eq!(live["state"], "live", "{live:#}");
    assert_eq!(diff_paths(&live), ["first.txt", "second.txt"], "{live:#}");

    std::fs::write(&release, "").unwrap();
    setup.finished(id).await;
    let frozen = setup.diff_of(id, "work").await;
    assert_eq!(frozen["state"], "frozen", "{frozen:#}");
    assert_eq!(
        diff_paths(&frozen),
        ["first.txt", "second.txt"],
        "{frozen:#}"
    );
}

#[tokio::test]
async fn resume_back_to_a_gate_keeps_the_frozen_text() {
    let setup = Setup::faked().await;
    setup.git_init();
    let id = setup
        .run(&[step_with(
            "draft",
            "omp",
            "Write. FAKE_DIRTY=draft.txt:one",
            "gate: true",
        )])
        .await;
    setup.waiting(id, "draft").await;
    let at_the_gate = setup.diff_of(id, "draft").await;
    assert_eq!(at_the_gate["state"], "frozen", "{at_the_gate:#}");
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    std::fs::write(setup.repo.join("later.txt"), "later\n").unwrap();

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(row(&setup.detail(id).await, "draft")["waiting_for"], "gate");
    assert_eq!(setup.diff_of(id, "draft").await, at_the_gate);
}

#[tokio::test]
async fn resume_of_an_interactive_step_makes_its_diff_live_again() {
    let setup = Setup::faked().await;
    setup.git_init();
    let id = setup
        .run(&[tui_step("talk", "omp", "Talk it over.", "")])
        .await;
    let detail = setup.waiting_with_terminal(id, "talk").await;
    setup.replies("omp", &session_id(&detail, "talk"), 1).await;
    std::fs::write(setup.repo.join("typed.txt"), "typed\n").unwrap();
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(setup.diff_of(id, "talk").await["state"], "frozen");

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup
        .wait_for(id, "the Terminal to be reopened", |detail| {
            row(detail, "talk")["terminal"]["state"] == "running"
        })
        .await;
    std::fs::write(setup.repo.join("more.txt"), "more\n").unwrap();
    let live = setup.diff_of(id, "talk").await;
    assert_eq!(live["state"], "live", "{live:#}");
    assert!(
        diff_paths(&live).contains(&"typed.txt".to_string())
            && diff_paths(&live).contains(&"more.txt".to_string()),
        "{live:#}"
    );
}

// --- The Step diff of an item of a repeated step (ticket #183, spec #177).

impl Setup {
    /// `GET /api/workflows/{id}/steps/{step}/items/{item}/diff`.
    async fn item_diff(&self, id: i64, step: &str, item: &str) -> (StatusCode, Value) {
        self.get(&format!(
            "/api/workflows/{id}/steps/{step}/items/{item}/diff"
        ))
        .await
    }

    /// Runs `tickets` (oh-my-pi, replying with `reply`), then `implement`
    /// once per item of its deliverable (on `source`, `repeated_extra` lines
    /// after its prompt), and nothing after it: a step after it would
    /// receive the items' prompts, markers included.
    async fn run_items_only(&self, source: &str, reply: &str, repeated_extra: &str) -> i64 {
        let marker = self.reply_marker("items", reply);
        self.run(&[
            step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
            step_with(
                "implement",
                source,
                "do implement",
                &format!("for_each: tickets\n{repeated_extra}"),
            ),
        ])
        .await
    }

    /// The item's diff, which must answer `200`.
    async fn item_diff_of(&self, id: i64, step: &str, item: &str) -> Value {
        let (status, diff) = self.item_diff(id, step, item).await;
        assert_eq!(status, StatusCode::OK, "{diff:#}");
        diff
    }
}

#[tokio::test]
async fn the_format_of_a_repeated_step_applies_to_each_item_and_a_mismatching_item_fails() {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let block = items_block(&[("t1", &[], "do t1"), ("t2", &[], "do t2")]);

        let id = setup
            .run_items_only(source, &block, "deliverable_format: '## Item t1'")
            .await;
        let detail = setup.finished(id).await;

        assert_eq!(detail["status"], "failed", "{source}: {detail:#}");
        assert_eq!(item_row(&detail, "implement", "t1")["status"], "done");
        let t2 = item_row(&detail, "implement", "t2");
        assert_eq!(t2["status"], "failed", "{source}: {detail:#}");
        let reason = t2["failure"].as_str().unwrap();
        assert!(
            reason.contains("deliverable_format") && reason.contains("## Item t1"),
            "{source}: {reason}"
        );
    }
}

#[tokio::test]
async fn step_done_on_an_interactive_item_whose_deliverable_does_not_match_the_format_answers_409_and_ends_with_a_matching_one()
 {
    for source in ["omp", "claude-code", "opencode"] {
        let setup = Setup::faked().await;
        let block = items_block(&[("t1", &[], "do t1")]);
        let id = setup
            .run_interactive_items(source, &block, "deliverable_format: '^Statut : OK'")
            .await;
        let detail = setup.waiting_on_item(id, "t1").await;
        let terminal_id = item_terminal_id(&detail, "implement", "t1");

        setup.type_line(&terminal_id, "reply_marked just chatting");
        setup.session_file_holds("just chatting").await;
        let (status, body) = setup.done_item(id, "implement", "t1").await;

        assert_eq!(status, StatusCode::CONFLICT, "{source}: {body}");
        assert!(
            body.contains("^Statut : OK") && body.contains("just chatting"),
            "{source}: {body}"
        );
        let still = setup.detail(id).await;
        let t1 = item_row(&still, "implement", "t1");
        assert_eq!(t1["status"], "waiting", "{source}: {still:#}");
        assert_eq!(t1["terminal"]["id"], terminal_id.as_str(), "{source}");
        assert_eq!(row(&still, "review")["status"], "pending", "{source}");

        setup
            .say_and_end(id, "t1", &terminal_id, "Statut : OK — t1")
            .await;
        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "done", "{source}: {detail:#}");
        assert_eq!(
            item_row(&detail, "implement", "t1")["deliverable"],
            "Statut : OK — t1",
            "{source}"
        );
    }
}

#[tokio::test]
async fn each_item_of_a_repeated_step_has_a_live_then_frozen_diff_on_its_own_base() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("t1");
    let block = items_block(&[
        (
            "t1",
            &[],
            &format!("do t1 FAKE_COMMIT=a.txt:one {}", hold(&release)),
        ),
        ("t2", &[], "do t2 FAKE_COMMIT=b.txt:two"),
    ]);
    let id = setup.run_items_only("omp", &block, "").await;
    setup
        .wait_for(id, "t1 to run with its session", |detail| {
            let t1 = maybe_item(detail, "implement", "t1");
            t1["status"] == "running" && t1["session"].is_object()
        })
        .await;

    // While t1 runs: live, and only what changed since t1 started.
    std::fs::write(setup.repo.join("live.txt"), "now\n").unwrap();
    let live = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(live["state"], "live", "{live:#}");
    assert_eq!(diff_paths(&live), ["live.txt"], "{live:#}");
    // t2 has not started: no diff yet, and it says so.
    let waiting = setup.item_diff_of(id, "implement", "t2").await;
    assert_eq!(waiting["state"], "unavailable", "{waiting:#}");
    assert!(
        waiting["reason"].as_str().unwrap().contains("not started"),
        "{waiting:#}"
    );

    // Every item is done: each froze what it left, from its own base, so
    // t2's diff holds neither t1's commit nor t1's file.
    std::fs::write(&release, "").unwrap();
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    let t1 = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(t1["state"], "frozen", "{t1:#}");
    assert_eq!(diff_paths(&t1), ["a.txt", "live.txt"], "{t1:#}");
    let t2 = setup.item_diff_of(id, "implement", "t2").await;
    assert_eq!(t2["state"], "frozen", "{t2:#}");
    assert_eq!(diff_paths(&t2), ["b.txt"], "{t2:#}");

    // Frozen: the Archive's text is read, whatever the directory does next.
    std::fs::write(setup.repo.join("after.txt"), "later\n").unwrap();
    assert_eq!(setup.item_diff_of(id, "implement", "t2").await, t2);
}

#[tokio::test]
async fn the_item_diff_route_answers_404_for_an_unknown_workflow_step_or_item_and_for_items_not_frozen_yet()
 {
    let setup = Setup::faked().await;
    let release = setup.release_path("tickets");
    let marker = setup.reply_marker("items", &items_block(&[("t1", &[], "do t1")]));
    // `tickets` holds, so `implement`'s items are not frozen yet.
    let id = setup
        .run(&[
            step_with(
                "tickets",
                "omp",
                &format!("do tickets {marker} {}", hold(&release)),
                "",
            ),
            step_with("implement", "omp", "do implement", "for_each: tickets"),
            step("plain", ""),
        ])
        .await;
    setup
        .wait_for(id, "tickets to run", |detail| {
            row(detail, "tickets")["status"] == "running"
        })
        .await;
    let uris =
        |step: &str, item: &str| format!("/api/workflows/{id}/steps/{step}/items/{item}/diff");
    for uri in [
        "/api/workflows/9999/steps/implement/items/t1/diff".to_string(),
        "/api/workflows/abc/steps/implement/items/t1/diff".to_string(),
        uris("nope", "t1"),
        // The items are not frozen yet.
        uris("implement", "t1"),
        // A step that does not repeat has no items.
        uris("plain", "t1"),
    ] {
        let (status, _) = setup.get(&uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }

    std::fs::write(&release, "").unwrap();
    setup.finished(id).await;
    let (status, _) = setup.item_diff(id, "implement", "nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = setup.item_diff(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::OK);
    // The step route on a repeated step is still `409`.
    let (status, text) = setup
        .send(
            "GET",
            &format!("/api/workflows/{id}/steps/implement/diff"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
}

#[tokio::test]
async fn a_refused_items_gate_makes_its_diff_live_again_on_the_same_base_then_frozen_again() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("rework");
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=a.txt:one"),
        ("t2", &[], "do t2"),
    ]);
    let id = setup.run_items_only("omp", &block, "gate: true").await;
    setup
        .wait_for(id, "the gate of t1", |detail| {
            maybe_item(detail, "implement", "t1")["waiting_for"] == "gate"
        })
        .await;
    let at_gate = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(at_gate["state"], "frozen", "{at_gate:#}");
    assert_eq!(diff_paths(&at_gate), ["a.txt"], "{at_gate:#}");

    // Refused: the resumed session works, so the diff is live again, on the
    // same base: the first attempt's change is still in it.
    let comment = format!("rework FAKE_COMMIT=b.txt:two {}", hold(&release));
    let (status, body) = setup.refuse_item(id, "implement", "t1", &comment).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup
        .wait_for(id, "t1 to run again", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "running"
        })
        .await;
    let live = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(live["state"], "live", "{live:#}");
    assert_eq!(diff_paths(&live), ["a.txt"], "{live:#}");

    // Asked again: frozen again, the correction next to the first attempt.
    std::fs::write(&release, "").unwrap();
    setup
        .wait_for(id, "the gate of t1 again", |detail| {
            maybe_item(detail, "implement", "t1")["waiting_for"] == "gate"
        })
        .await;
    let again = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(again["state"], "frozen", "{again:#}");
    assert_eq!(diff_paths(&again), ["a.txt", "b.txt"], "{again:#}");

    // Approve keeps the frozen text; t2 has a base of its own, taken once
    // t1 was approved, so it holds nothing of t1's work.
    let (status, body) = setup.approve_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup
        .wait_for(id, "the gate of t2", |detail| {
            maybe_item(detail, "implement", "t2")["waiting_for"] == "gate"
        })
        .await;
    assert_eq!(setup.item_diff_of(id, "implement", "t1").await, again);
    let t2 = setup.item_diff_of(id, "implement", "t2").await;
    assert_eq!(t2["state"], "frozen", "{t2:#}");
    assert_eq!(t2["files"], json!([]), "{t2:#}");
    let (status, body) = setup.approve_item(id, "implement", "t2").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup.finished(id).await;
}

#[tokio::test]
async fn a_retry_of_a_failed_item_keeps_its_base_so_the_failed_attempts_leftovers_stay_in_its_diff()
{
    let setup = Setup::faked().await;
    setup.git_init();
    let (fail_marker, fixed) = setup.fail_until("t1");
    let gate = setup.release_path("retry");
    // The first attempt is not held; the second is, once the test says so.
    std::fs::write(&gate, "").unwrap();
    let block = items_block(&[(
        "t1",
        &[],
        &format!(
            "do t1 FAKE_DIRTY=left.txt:one {fail_marker} {}",
            hold(&gate)
        ),
    )]);
    let id = setup.run_items_only("omp", &block, "").await;
    let failed = setup.finished(id).await;
    assert_eq!(
        item_row(&failed, "implement", "t1")["status"],
        "failed",
        "{failed:#}"
    );
    let frozen = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(frozen["state"], "frozen", "{frozen:#}");
    assert_eq!(diff_paths(&frozen), ["left.txt"], "{frozen:#}");

    std::fs::remove_file(&gate).unwrap();
    std::fs::write(&fixed, "").unwrap();
    let (status, body) = setup.retry_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // The new attempt runs: live on the same base, the leftovers shown.
    setup
        .wait_for(id, "t1 to run again", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "running"
        })
        .await;
    let live = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(live["state"], "live", "{live:#}");
    assert_eq!(diff_paths(&live), ["left.txt"], "{live:#}");

    std::fs::write(&gate, "").unwrap();
    let done = setup.finished(id).await;
    assert_eq!(done["status"], "done", "{done:#}");
    let again = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(again["state"], "frozen", "{again:#}");
    assert_eq!(diff_paths(&again), ["left.txt"], "{again:#}");
}

#[tokio::test]
async fn a_takeover_of_a_failed_item_makes_its_diff_live_again_with_the_users_edits_and_step_done_freezes_it()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        setup.git_init();
        let block = items_block(&[("t1", &[], "FAKE_EXIT_LATE FAKE_COMMIT=a.txt:one Write.")]);
        let id = setup.run_items_only(source, &block, "").await;
        let failed = setup.finished(id).await;
        assert_eq!(
            item_row(&failed, "implement", "t1")["status"],
            "failed",
            "{source}: {failed:#}"
        );
        let frozen = setup.item_diff_of(id, "implement", "t1").await;
        assert_eq!(frozen["state"], "frozen", "{source}: {frozen:#}");
        assert_eq!(diff_paths(&frozen), ["a.txt"], "{source}: {frozen:#}");

        let (status, body) = setup.takeover_item(id, "implement", "t1").await;
        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        setup.item_running_in(id, "t1", &terminal).await;

        // Live again, on the same base: the item's work and the user's own.
        std::fs::write(setup.repo.join("mine.txt"), "by hand\n").unwrap();
        let live = setup.item_diff_of(id, "implement", "t1").await;
        assert_eq!(live["state"], "live", "{source}: {live:#}");
        assert_eq!(
            diff_paths(&live),
            ["a.txt", "mine.txt"],
            "{source}: {live:#}"
        );

        // Step done freezes it, edits included.
        setup.type_line(&terminal, "reply_marked the finished item");
        setup.session_file_holds("the finished item").await;
        let (status, body) = setup.done_item(id, "implement", "t1").await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        setup.finished(id).await;
        let ended = setup.item_diff_of(id, "implement", "t1").await;
        assert_eq!(ended["state"], "frozen", "{source}: {ended:#}");
        assert_eq!(
            diff_paths(&ended),
            ["a.txt", "mine.txt"],
            "{source}: {ended:#}"
        );
        std::fs::write(setup.repo.join("after.txt"), "later\n").unwrap();
        assert_eq!(
            setup.item_diff_of(id, "implement", "t1").await,
            ended,
            "{source}"
        );
    }
}

#[tokio::test]
async fn stop_freezes_the_diff_of_a_running_item_and_resume_makes_it_live_again_on_the_same_base() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("t1");
    let block = items_block(&[
        ("t1", &[], &format!("do t1 {}", hold(&release))),
        ("t2", &[], "do t2"),
    ]);
    let id = setup.run_items_only("omp", &block, "").await;
    setup
        .wait_for(id, "t1 to run with its session", |detail| {
            let t1 = maybe_item(detail, "implement", "t1");
            t1["status"] == "running" && t1["session"].is_object()
        })
        .await;
    std::fs::write(setup.repo.join("first.txt"), "first\n").unwrap();
    assert_eq!(
        setup.item_diff_of(id, "implement", "t1").await["state"],
        "live"
    );

    let (status, body) = setup.stop(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let frozen = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(frozen["state"], "frozen", "{frozen:#}");
    assert_eq!(diff_paths(&frozen), ["first.txt"], "{frozen:#}");
    // t2 never started: it has no diff and no base.
    assert_eq!(
        setup.item_diff_of(id, "implement", "t2").await["state"],
        "unavailable"
    );
    std::fs::write(setup.repo.join("after-stop.txt"), "x\n").unwrap();
    assert_eq!(setup.item_diff_of(id, "implement", "t1").await, frozen);

    // Resume: live again on the same base, then frozen at its exit.
    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    std::fs::write(setup.repo.join("second.txt"), "second\n").unwrap();
    let live = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(live["state"], "live", "{live:#}");
    assert_eq!(
        diff_paths(&live),
        ["after-stop.txt", "first.txt", "second.txt"],
        "{live:#}"
    );
    std::fs::write(&release, "").unwrap();
    let done = setup.finished(id).await;
    assert_eq!(done["status"], "done", "{done:#}");
    let ended = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(ended["state"], "frozen", "{ended:#}");
    assert_eq!(
        diff_paths(&ended),
        ["after-stop.txt", "first.txt", "second.txt"],
        "{ended:#}"
    );
    // t2 took its own base when it started, after everything above.
    let t2 = setup.item_diff_of(id, "implement", "t2").await;
    assert_eq!(t2["state"], "frozen", "{t2:#}");
    assert_eq!(t2["files"], json!([]), "{t2:#}");
}

// --- The Step diff of an item of a parallel step (ticket #184, spec #177).

#[tokio::test]
async fn a_parallel_items_diff_is_its_own_commit_frozen_before_its_merge_and_readable_after_its_worktree_is_removed()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("go");
    let wait = format!("FAKE_WAIT_UNTIL={}", release.display());
    // Both items run at once, each in a worktree of its own; t3 starts once
    // t1 is merged, so its base already holds t1's file.
    let block = items_block(&[
        ("t1", &[], &format!("do t1 {wait} FAKE_COMMIT=a.txt:one")),
        ("t2", &[], &format!("do t2 {wait} FAKE_COMMIT=b.txt:two")),
        ("t3", &["t1"], "do t3 FAKE_COMMIT=c.txt:three"),
        // Last, with no marker: the step after the repeated one would take
        // the markers of the last item echoed in its deliverable for its own.
        ("t4", &["t3"], "do t4"),
    ]);
    let id = setup.run_parallel_items(&block, "").await;
    setup
        .wait_for(id, "t1 and t2 to run", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "running"
                && maybe_item(detail, "implement", "t2")["status"] == "running"
        })
        .await;

    // Live: the item's own worktree, not the Workflow's directory.
    let worktree = setup.worktrees.join(id.to_string()).join("t1");
    std::fs::write(worktree.join("typing.txt"), "now\n").unwrap();
    std::fs::write(setup.repo.join("elsewhere.txt"), "not t1's\n").unwrap();
    let live = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(live["state"], "live", "{live:#}");
    assert_eq!(diff_paths(&live), ["typing.txt"], "{live:#}");
    std::fs::remove_file(worktree.join("typing.txt")).unwrap();
    std::fs::remove_file(setup.repo.join("elsewhere.txt")).unwrap();

    std::fs::write(&release, "").unwrap();
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");

    // Merged and removed: each diff is the item's own commit, not the merge
    // result nor the other item's work.
    eventually("the worktrees to go", || setup.worktree_paths().len() == 1).await;
    for (item, file) in [("t1", "a.txt"), ("t2", "b.txt"), ("t3", "c.txt")] {
        let diff = setup.item_diff_of(id, "implement", item).await;
        assert_eq!(diff["state"], "frozen", "{item}: {diff:#}");
        assert_eq!(diff_paths(&diff), [file], "{item}: {diff:#}");
        assert_eq!(diff["files"][0]["status"], "added", "{item}: {diff:#}");
        assert_eq!(diff["additions"], 1, "{item}: {diff:#}");
    }
}

#[tokio::test]
async fn a_merge_that_conflicts_leaves_the_items_frozen_diff() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("go");
    let wait = format!("FAKE_WAIT_UNTIL={}", release.display());
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=README:one"),
        ("t2", &[], &format!("do t2 {wait} FAKE_COMMIT=README:two")),
    ]);
    let id = setup.run_parallel_items(&block, "").await;
    setup
        .wait_for(id, "t1 to be merged", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "done"
        })
        .await;
    std::fs::write(&release, "").unwrap();
    let detail = setup.finished(id).await;
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "failed"],
        "{detail:#}"
    );

    // t2's worktree is kept and its diff is its own change to README.
    let diff = setup.item_diff_of(id, "implement", "t2").await;
    assert_eq!(diff["state"], "frozen", "{diff:#}");
    assert_eq!(diff_paths(&diff), ["README"], "{diff:#}");
    let patch = diff["files"][0]["patch"].as_str().unwrap();
    assert!(patch.contains("+two") && !patch.contains("+one"), "{patch}");
}

#[tokio::test]
async fn an_item_that_ends_with_uncommitted_changes_fails_and_keeps_its_frozen_diff() {
    let setup = Setup::faked().await;
    setup.git_init();
    let block = items_block(&[(
        "t1",
        &[],
        "do t1 FAKE_COMMIT=a.txt:one FAKE_DIRTY=notes.txt:draft",
    )]);
    let id = setup.run_parallel_items(&block, "").await;
    let detail = setup.finished(id).await;
    let failure = item_row(&detail, "implement", "t1")["failure"]
        .as_str()
        .unwrap();
    assert!(failure.starts_with("uncommitted changes"), "{failure}");

    let diff = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(diff["state"], "frozen", "{diff:#}");
    assert_eq!(diff_paths(&diff), ["a.txt", "notes.txt"], "{diff:#}");
}

#[tokio::test]
async fn retry_of_a_failed_parallel_item_takes_a_new_base_so_its_diff_shows_only_the_new_attempt() {
    let setup = Setup::faked().await;
    setup.git_init();
    let (fail, release) = setup.fail_until("t2");
    // t1 is merged while t2 is failed: t2's new worktree already holds
    // b.txt, which the first base did not.
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=b.txt:one"),
        ("t2", &[], &format!("do t2 FAKE_COMMIT=a.txt:old {fail}")),
        ("t3", &["t2"], "do t3"),
    ]);
    let id = setup.run_parallel_items(&block, "").await;
    setup
        .wait_for(id, "t1 done and t2 failed", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "done"
                && maybe_item(detail, "implement", "t2")["status"] == "failed"
        })
        .await;
    let failed = setup.item_diff_of(id, "implement", "t2").await;
    assert_eq!(diff_paths(&failed), ["a.txt"], "{failed:#}");
    std::fs::write(&release, "").unwrap();

    let (status, body) = setup.retry_item(id, "implement", "t2").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    let diff = setup.item_diff_of(id, "implement", "t2").await;
    assert_eq!(diff["state"], "frozen", "{diff:#}");
    // Not b.txt: t1's file is in the new base.
    assert_eq!(diff_paths(&diff), ["a.txt"], "{diff:#}");
}

#[tokio::test]
async fn resume_of_a_killed_parallel_item_takes_a_new_base_so_its_diff_shows_only_the_new_attempt()
{
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("t1");
    let block = items_block(&[
        (
            "t1",
            &[],
            &format!("do t1 {} FAKE_COMMIT=a.txt:one", hold(&release)),
        ),
        ("t2", &["t1"], "do t2"),
    ]);
    let id = setup.run_parallel_items(&block, "").await;
    let running = setup
        .wait_for(id, "t1 to run with its session", |detail| {
            let t1 = maybe_item(detail, "implement", "t1");
            t1["status"] == "running" && t1["session"].is_object()
        })
        .await;
    let killed = item_session_id(&running, "implement", "t1");
    let _ = setup.hanging(1).await;
    let worktree = setup.worktrees.join(id.to_string()).join("t1");
    setup.commit_in(&worktree, "wip.txt", "wip\n");

    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup.stopped(id).await;
    // Frozen at the Stop: the killed attempt's work.
    let frozen = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(frozen["state"], "frozen", "{frozen:#}");
    assert_eq!(diff_paths(&frozen), ["wip.txt"], "{frozen:#}");
    // The Workflow's directory moves on while it is stopped.
    setup.commit_in(&setup.repo, "base.txt", "base\n");

    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup
        .item_runs_a_session_other_than(id, "t1", &killed)
        .await;
    // Live again, on the new base: the thrown-away attempt is gone.
    setup.commit_in(&worktree, "typing.txt", "now\n");
    let live = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(live["state"], "live", "{live:#}");
    assert_eq!(diff_paths(&live), ["typing.txt"], "{live:#}");

    std::fs::write(&release, "").unwrap();
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    let diff = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(diff["state"], "frozen", "{diff:#}");
    assert_eq!(diff_paths(&diff), ["a.txt", "typing.txt"], "{diff:#}");
}

#[tokio::test]
async fn an_interactive_parallel_items_diff_is_its_worktrees_live_and_frozen_by_step_done_before_the_merge()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=a.txt:one"),
        ("t2", &[], "do t2 FAKE_COMMIT=b.txt:two"),
    ]);
    let id = setup.run_interactive_parallel_items("omp", &block).await;
    let detail = setup
        .wait_for(id, "both items to wait in their Terminals", |detail| {
            ["t1", "t2"].iter().all(|item| {
                let row = maybe_item(detail, "implement", item);
                row["status"] == "waiting"
                    && row["terminal"].is_object()
                    && row["session"].is_object()
            })
        })
        .await;
    for (item, file) in [("t1", "a.txt"), ("t2", "b.txt")] {
        let live = setup.item_diff_of(id, "implement", item).await;
        assert_eq!(live["state"], "live", "{item}: {live:#}");
        assert_eq!(diff_paths(&live), [file], "{item}: {live:#}");
    }

    let terminal = item_terminal_id(&detail, "implement", "t1");
    setup
        .say_and_end(id, "t1", &terminal, "the work of t1")
        .await;
    setup
        .wait_for(id, "t1 to be done", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "done"
        })
        .await;

    // t1 is merged and its worktree gone: its diff is still its commit.
    let frozen = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(frozen["state"], "frozen", "{frozen:#}");
    assert_eq!(diff_paths(&frozen), ["a.txt"], "{frozen:#}");
    // t2 is untouched by t1's merge: still live on its own worktree.
    let live = setup.item_diff_of(id, "implement", "t2").await;
    assert_eq!(live["state"], "live", "{live:#}");
    assert_eq!(diff_paths(&live), ["b.txt"], "{live:#}");
}

#[tokio::test]
async fn an_interactive_sequential_items_diff_is_live_while_its_terminal_is_open_and_frozen_by_step_done_and_leaves_out_what_was_there_before()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        setup.git_init();
        // The user's work in progress, there before the first item starts.
        std::fs::write(setup.repo.join("before.txt"), "mine\n").unwrap();
        let block = items_block(&[
            ("t1", &[], "do t1 FAKE_COMMIT=a.txt:one"),
            ("t2", &["t1"], "do t2 FAKE_COMMIT=b.txt:two"),
        ]);
        let id = setup.run_interactive_items(source, &block, "").await;
        let detail = setup.waiting_on_item(id, "t1").await;
        let first_terminal = item_terminal_id(&detail, "implement", "t1");
        // The session is named before the Source commits: wait for its prompt.
        setup.session_file_holds("## Item t1").await;

        // The Terminal is open: live, and only what changed since t1 started.
        let live = setup.item_diff_of(id, "implement", "t1").await;
        assert_eq!(live["state"], "live", "{source}: {live:#}");
        assert_eq!(diff_paths(&live), ["a.txt"], "{source}: {live:#}");
        std::fs::write(setup.repo.join("mine.txt"), "typed\n").unwrap();
        let live = setup.item_diff_of(id, "implement", "t1").await;
        assert_eq!(live["state"], "live", "{source}: {live:#}");
        assert_eq!(
            diff_paths(&live),
            ["a.txt", "mine.txt"],
            "{source}: {live:#}"
        );
        // t2 has not started: no diff yet, and it says so.
        let waiting = setup.item_diff_of(id, "implement", "t2").await;
        assert_eq!(waiting["state"], "unavailable", "{source}: {waiting:#}");

        // Step done freezes it, with what the item left.
        setup
            .say_and_end(id, "t1", &first_terminal, "the work of t1")
            .await;
        setup.waiting_on_item(id, "t2").await;
        setup.session_file_holds("## Item t2").await;
        let frozen = setup.item_diff_of(id, "implement", "t1").await;
        assert_eq!(frozen["state"], "frozen", "{source}: {frozen:#}");
        assert_eq!(
            diff_paths(&frozen),
            ["a.txt", "mine.txt"],
            "{source}: {frozen:#}"
        );

        // Frozen: the Archive's text is read, whatever the directory does next.
        std::fs::write(setup.repo.join("after.txt"), "later\n").unwrap();
        assert_eq!(
            setup.item_diff_of(id, "implement", "t1").await,
            frozen,
            "{source}"
        );
        // The next item starts on its own base: t1's work is not in its diff.
        let next = setup.item_diff_of(id, "implement", "t2").await;
        assert_eq!(next["state"], "live", "{source}: {next:#}");
        assert_eq!(
            diff_paths(&next),
            ["after.txt", "b.txt"],
            "{source}: {next:#}"
        );
    }
}

// --- The overlap warning of a Step diff (ticket #185, spec #177).

/// The overlaps of a diff as `step` or `step/item`, in the order given.
fn overlap_names(diff: &Value) -> Vec<String> {
    diff["overlaps"]
        .as_array()
        .unwrap_or_else(|| panic!("no overlaps in {diff:#}"))
        .iter()
        .map(|overlap| match overlap["item_id"].as_str() {
            Some(item) => format!("{}/{item}", overlap["step_id"].as_str().unwrap()),
            None => overlap["step_id"].as_str().unwrap().to_string(),
        })
        .collect()
}

#[tokio::test]
async fn two_independent_steps_running_at_once_in_the_workflows_directory_report_each_other_live_and_frozen()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("both");
    let held = format!("do held {}", hold(&release));
    setup.write_template(
        "flow",
        &template_of(&[
            step_with("left", "omp", &held, ""),
            step_with("right", "omp", &held, ""),
            step_with("later", "omp", "do later", "needs: [left, right]"),
        ]),
    );
    let id = setup.launch_ok(json!({})).await;
    setup
        .wait_for(id, "both steps to run", |detail| {
            row(detail, "left")["status"] == "running"
                && row(detail, "right")["status"] == "running"
        })
        .await;

    // Live, each names the other and nothing else; "later" has not started.
    let left = setup.diff_of(id, "left").await;
    assert_eq!(left["state"], "live", "{left:#}");
    assert_eq!(overlap_names(&left), ["right"], "{left:#}");
    assert_eq!(overlap_names(&setup.diff_of(id, "right").await), ["left"]);
    let later = setup.diff_of(id, "later").await;
    assert_eq!(later["state"], "unavailable", "{later:#}");
    assert_eq!(overlap_names(&later), Vec::<String>::new(), "{later:#}");

    // Frozen, and once "later" has run after both: it overlaps neither.
    std::fs::write(&release, "").unwrap();
    setup.finished(id).await;
    let left = setup.diff_of(id, "left").await;
    assert_eq!(left["state"], "frozen", "{left:#}");
    assert_eq!(overlap_names(&left), ["right"], "{left:#}");
    assert_eq!(overlap_names(&setup.diff_of(id, "right").await), ["left"]);
}

#[tokio::test]
async fn parallel_items_overlap_neither_each_other_nor_a_step_running_at_the_same_time() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("go");
    let wait = hold(&release);
    let block = items_block(&[
        ("t1", &[], &format!("do t1 {wait} FAKE_COMMIT=a.txt:one")),
        ("t2", &[], &format!("do t2 {wait} FAKE_COMMIT=b.txt:two")),
    ]);
    let marker = setup.reply_marker("items", &block);
    setup.write_template(
        "flow",
        &template_of(&[
            step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
            step_with(
                "implement",
                "omp",
                "do implement",
                "for_each: tickets\nparallel: true",
            ),
            // Runs in the Workflow's directory while the items run in theirs.
            step_with(
                "side",
                "omp",
                &format!("do side {wait}"),
                "needs: [tickets]",
            ),
        ]),
    );
    let id = setup.launch_ok(json!({})).await;
    setup
        .wait_for(id, "the items and the side step to run", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "running"
                && maybe_item(detail, "implement", "t2")["status"] == "running"
                && row(detail, "side")["status"] == "running"
        })
        .await;

    for item in ["t1", "t2"] {
        let diff = setup.item_diff_of(id, "implement", item).await;
        assert_eq!(
            overlap_names(&diff),
            Vec::<String>::new(),
            "{item}: {diff:#}"
        );
    }
    let side = setup.diff_of(id, "side").await;
    assert_eq!(overlap_names(&side), Vec::<String>::new(), "{side:#}");

    std::fs::write(&release, "").unwrap();
    setup.finished(id).await;
    for item in ["t1", "t2"] {
        let diff = setup.item_diff_of(id, "implement", item).await;
        assert_eq!(diff["state"], "frozen", "{item}: {diff:#}");
        assert_eq!(
            overlap_names(&diff),
            Vec::<String>::new(),
            "{item}: {diff:#}"
        );
    }
}

#[tokio::test]
async fn the_items_of_a_repeated_step_that_is_not_parallel_overlap_a_step_running_beside_them() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("go");
    let block = items_block(&[("t1", &[], &format!("do t1 {}", hold(&release)))]);
    let marker = setup.reply_marker("items", &block);
    setup.write_template(
        "flow",
        &template_of(&[
            step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
            step_with("implement", "omp", "do implement", "for_each: tickets"),
            step_with(
                "side",
                "omp",
                &format!("do side {}", hold(&release)),
                "needs: [tickets]",
            ),
        ]),
    );
    let id = setup.launch_ok(json!({})).await;
    setup
        .wait_for(id, "the item and the side step to run", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "running"
                && row(detail, "side")["status"] == "running"
        })
        .await;

    let item = setup.item_diff_of(id, "implement", "t1").await;
    let side = setup.diff_of(id, "side").await;

    assert_eq!(overlap_names(&item), ["side"], "{item:#}");
    assert_eq!(overlap_names(&side), ["implement/t1"], "{side:#}");
    std::fs::write(&release, "").unwrap();
    setup.finished(id).await;
}

#[tokio::test]
async fn overlaps_list_the_items_of_a_repeated_step_in_run_order_not_block_order() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("go");
    // `t2` is listed first but needs `t1`, so `t1` runs first.
    let block = items_block(&[("t2", &["t1"], "do t2"), ("t1", &[], "do t1")]);
    let marker = setup.reply_marker("items", &block);
    setup.write_template(
        "flow",
        &template_of(&[
            step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
            step_with("implement", "omp", "do implement", "for_each: tickets"),
            step_with(
                "side",
                "omp",
                &format!("do side {}", hold(&release)),
                "needs: [tickets]",
            ),
        ]),
    );
    let id = setup.launch_ok(json!({})).await;
    setup
        .wait_for(id, "both items to be done beside the side step", |detail| {
            row(detail, "implement")["status"] == "done"
                && row(detail, "side")["status"] == "running"
        })
        .await;

    let side = setup.diff_of(id, "side").await;

    assert_eq!(
        overlap_names(&side),
        ["implement/t1", "implement/t2"],
        "{side:#}"
    );
    std::fs::write(&release, "").unwrap();
    setup.finished(id).await;
}

#[tokio::test]
async fn overlaps_are_given_even_when_the_diff_is_unavailable() {
    let setup = Setup::faked().await;
    let release = setup.release_path("plain");
    let held = format!("do held {}", hold(&release));
    let (project, root) = setup.declare_plain_project(&[
        step_with("left", "omp", &held, ""),
        step_with("right", "omp", &held, ""),
    ]);
    let (status, text) = setup.launch_plain(project, &root).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    let id = json_of(&text)["id"].as_i64().unwrap();
    setup
        .wait_for(id, "both steps to run", |detail| {
            row(detail, "left")["status"] == "running"
                && row(detail, "right")["status"] == "running"
        })
        .await;

    let left = setup.diff_of(id, "left").await;

    assert_eq!(left["state"], "unavailable", "{left:#}");
    assert_eq!(overlap_names(&left), ["right"], "{left:#}");
    std::fs::write(&release, "").unwrap();
    setup.finished(id).await;
}

// --- The Status history (ticket #223, spec #214, ADR 0019).

/// One row of `workflow_unit_states`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Interval {
    state: String,
    started_at: chrono::DateTime<chrono::FixedOffset>,
    ended_at: Option<chrono::DateTime<chrono::FixedOffset>>,
}

impl Interval {
    /// Whether the interval ended at the very instant `next` started: the
    /// two were written in the same write.
    fn is_followed_by(&self, next: &Interval) -> bool {
        self.ended_at == Some(next.started_at)
    }
}

impl Setup {
    /// The Status history of `unit` (`step`, or `step/item`) in write order.
    fn history(&self, id: i64, unit: &str) -> Vec<Interval> {
        let (step, item) = match unit.split_once('/') {
            Some((step, item)) => (step, Some(item)),
            None => (unit, None),
        };
        let conn = archive::open_read_only(&self.db_path).unwrap();
        let mut statement = conn
            .prepare(
                "SELECT state, started_at, ended_at FROM workflow_unit_states
                 WHERE workflow_id = ?1 AND step_id = ?2 AND item_id IS ?3 ORDER BY rowid",
            )
            .unwrap();
        let date = |text: String| chrono::DateTime::parse_from_rfc3339(&text).unwrap();
        statement
            .query_map(rusqlite::params![id, step, item], |row| {
                Ok(Interval {
                    state: row.get(0)?,
                    started_at: date(row.get(1)?),
                    ended_at: row.get::<_, Option<String>>(2)?.map(date),
                })
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    }

    /// The states of [`Setup::history`], in order.
    fn states(&self, id: i64, unit: &str) -> Vec<String> {
        self.history(id, unit)
            .into_iter()
            .map(|interval| interval.state)
            .collect()
    }

    /// The Status history of `unit` once its states are `expected`: the
    /// write of a state that follows no status change (the queue) comes a
    /// moment after the status of the Workflow shows.
    async fn history_is(&self, id: i64, unit: &str, expected: &[&str]) -> Vec<Interval> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let states = self.states(id, unit);
            if states == expected {
                return self.history(id, unit);
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the states {expected:?} of {unit}, got {states:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test]
async fn a_gated_step_records_running_then_gate_and_approving_it_closes_the_gate() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("spec", "omp", "Write the spec.", "gate: true"),
            step_with("build", "omp", "Build it.", "needs: [spec]"),
        ])
        .await;

    setup.waiting(id, "spec").await;

    // One write per change: running ended where the gate began, the gate
    // is open, the step that did not start has no row.
    let spec = setup.history(id, "spec");
    assert_eq!(setup.states(id, "spec"), ["running", "gate"]);
    assert!(spec[0].is_followed_by(&spec[1]), "{spec:?}");
    assert_eq!(spec[1].ended_at, None);
    assert!(setup.states(id, "build").is_empty());

    let (status, body) = setup.approve(id, "spec").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(setup.finished(id).await["status"], "done");

    // Done only closes: the gate ended before `build` began, and nothing is
    // left open.
    let spec = setup.history(id, "spec");
    assert_eq!(setup.states(id, "spec"), ["running", "gate"]);
    let gate_end = spec[1].ended_at.expect("the approved gate is closed");
    let build = setup.history(id, "build");
    assert_eq!(setup.states(id, "build"), ["running"]);
    assert!(gate_end <= build[0].started_at, "{spec:?} {build:?}");
    assert!(build[0].ended_at.is_some(), "{build:?}");
}

#[tokio::test]
async fn a_refused_gate_records_running_again_and_a_second_gate() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("draft", "omp", "Write.", "gate: true")])
        .await;
    let first = deliverable(&setup.waiting(id, "draft").await, "draft");

    let (status, body) = setup.refuse(id, "draft", "shorter").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup
        .wait_for(id, "the reworked deliverable", |detail| {
            let step = row(detail, "draft");
            step["status"] == "waiting" && step["deliverable"] != json!(first)
        })
        .await;

    // Only a Refuse goes from the gate back to running.
    let draft = setup.history(id, "draft");
    assert_eq!(
        setup.states(id, "draft"),
        ["running", "gate", "running", "gate"]
    );
    assert!(draft[0].is_followed_by(&draft[1]), "{draft:?}");
    assert!(draft[1].is_followed_by(&draft[2]), "{draft:?}");
    assert!(draft[2].is_followed_by(&draft[3]), "{draft:?}");
    assert_eq!(draft[3].ended_at, None);

    let (status, _) = setup.approve(id, "draft").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(setup.finished(id).await["status"], "done");
    let draft = setup.history(id, "draft");
    assert_eq!(draft.len(), 4);
    assert!(draft[3].ended_at.is_some(), "{draft:?}");
}

#[tokio::test]
async fn an_interactive_step_records_one_user_interval_that_reopen_and_step_done_do_not_split() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[tui_step(
                "talk",
                source,
                "Talk it over.",
                "permissions: edits",
            )])
            .await;
        setup.exit_source(id, "talk", source).await;
        // The agent worked on the prompt before it handed back.
        let before: &[&str] = &["running", "user"];
        setup.history_is(id, "talk", before).await;

        // Reopen terminal changes no state.
        let (status, body) = setup.reopen(id, "talk").await;
        assert_eq!(status, StatusCode::CREATED, "{source}: {body}");
        let reopened = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
        setup.running_in(id, "talk", &reopened).await;
        let talk = setup.history(id, "talk");
        assert_eq!(setup.states(id, "talk"), before, "{source}");
        assert_eq!(talk.last().unwrap().ended_at, None, "{source}");

        setup
            .say_and_end_step(id, "talk", &reopened, "the finished talk")
            .await;
        assert_eq!(setup.finished(id).await["status"], "done");
        let talk = setup.history(id, "talk");
        assert_eq!(setup.states(id, "talk"), before, "{source}");
        assert!(
            talk.last().unwrap().ended_at.is_some(),
            "{source}: {talk:?}"
        );
    }
}

impl Setup {
    /// The Workflow once step `step` is in its Step terminal, `running` or
    /// `waiting`, with a Terminal and a session: which of the two depends on
    /// what its agent did (see [`Setup::in_terminal_as`]).
    async fn in_step_terminal(&self, id: i64, step: &str) -> Value {
        self.wait_for(id, "the step to be in its Step terminal", |detail| {
            let step = row(detail, step);
            step["in_step_terminal"] == true
                && step["terminal"].is_object()
                && step["session"].is_object()
        })
        .await
    }

    /// The Workflow once step `step` is in `status` with a Terminal and a
    /// session.
    async fn in_terminal_as(&self, id: i64, step: &str, status: &str) -> Value {
        self.wait_for(
            id,
            &format!("the step to be {status} in its Terminal"),
            |detail| {
                let step = row(detail, step);
                step["status"] == status
                    && step["terminal"].is_object()
                    && step["session"].is_object()
            },
        )
        .await
    }
}

#[tokio::test]
async fn an_interactive_step_is_running_while_its_agent_works_and_waiting_once_it_handed_back() {
    for source in ["claude-code", "opencode", "omp"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[tui_step("talk", source, "FAKE_NO_REPLY Talk it over.", "")])
            .await;

        // Opened with its prompt: the agent works on it.
        let detail = setup.in_terminal_as(id, "talk", "running").await;
        let talk = row(&detail, "talk");
        assert_eq!(talk["waiting_for"], Value::Null, "{source}: {detail:#}");
        assert_eq!(talk["in_step_terminal"], true, "{source}: {detail:#}");
        assert_eq!(detail["status"], "running", "{source}: {detail:#}");
        let terminal_id = terminal_id(&detail, "talk");
        // The Home lists it among the running units, and counts it in progress.
        let (_, home) = setup.get("/api/workflows").await;
        assert_eq!(home[0]["status"], "running", "{source}: {home:#}");
        assert_eq!(
            home[0]["running"],
            json!([{ "step_id": "talk", "item_id": null }]),
            "{source}: {home:#}"
        );
        assert_eq!(home[0]["waiting"], json!([]), "{source}: {home:#}");

        // Its Reply ends the Agent turn: the user holds the hand.
        setup.type_line(&terminal_id, "reply the first answer");
        let detail = setup.in_terminal_as(id, "talk", "waiting").await;
        assert_eq!(
            row(&detail, "talk")["waiting_for"],
            "user",
            "{source}: {detail:#}"
        );
        assert_eq!(detail["status"], "waiting", "{source}: {detail:#}");
        let (_, home) = setup.get("/api/workflows").await;
        assert_eq!(home[0]["status"], "waiting", "{source}: {home:#}");
        assert_eq!(
            home[0]["waiting"],
            json!([{ "step_id": "talk", "item_id": null, "waiting_for": "user" }]),
            "{source}: {home:#}"
        );
        assert_eq!(home[0]["running"], json!([]), "{source}: {home:#}");

        // The user types a Prompt: the agent works again.
        setup.type_line(&terminal_id, "work");
        let detail = setup.in_terminal_as(id, "talk", "running").await;
        assert_eq!(detail["status"], "running", "{source}: {detail:#}");

        setup.type_line(&terminal_id, "reply the second answer");
        setup.in_terminal_as(id, "talk", "waiting").await;

        // One interval per switch, each written with the status change.
        let talk = setup.history(id, "talk");
        assert_eq!(
            setup.states(id, "talk"),
            ["running", "user", "running", "user"],
            "{source}"
        );
        assert!(talk[0].is_followed_by(&talk[1]), "{source}: {talk:?}");
        assert!(talk[1].is_followed_by(&talk[2]), "{source}: {talk:?}");
        assert!(talk[2].is_followed_by(&talk[3]), "{source}: {talk:?}");
        assert_eq!(talk[3].ended_at, None, "{source}");
    }
}

impl Setup {
    /// Appends `line` to the session file of oh-my-pi's session `session`,
    /// as its Source would.
    fn append_to_omp_session(&self, session: &str, line: &str) {
        let dir = self
            .db_path
            .parent()
            .unwrap()
            .join("home/.omp/agent/sessions/-fake-project");
        let suffix = format!("_{session}.jsonl");
        let path = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.to_string_lossy().ends_with(&suffix))
            .unwrap();
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        std::io::Write::write_all(&mut file, format!("{line}\n").as_bytes()).unwrap();
    }

    /// Appends `line` to the session file of Claude Code's session
    /// `session`, as its Source would.
    fn append_to_claude_session(&self, session: &str, line: &str) {
        let path = self
            .db_path
            .parent()
            .unwrap()
            .join("home/.claude/projects/-fake-project")
            .join(format!("{session}.jsonl"));
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        std::io::Write::write_all(&mut file, format!("{line}\n").as_bytes()).unwrap();
    }
}

/// A line of Claude Code's session `session` that leaves its Agent turn in
/// progress: a Tool call with no result.
fn claude_tool_call_line(session: &str) -> String {
    json!({
        "type": "assistant",
        "uuid": "late",
        "parentUuid": "p1",
        "sessionId": session,
        "timestamp": "2026-09-20T11:00:00.000Z",
        "cwd": "/tmp",
        "isSidechain": false,
        "requestId": "req_late",
        "message": {
            "id": "msg_late",
            "role": "assistant",
            "model": "fake-model",
            "content": [{ "type": "tool_use", "id": "toolu_late", "name": "Bash", "input": {} }],
            "stop_reason": "tool_use",
            "usage": { "input_tokens": 1, "output_tokens": 1 }
        }
    })
    .to_string()
}

#[tokio::test]
async fn when_the_source_exits_or_the_terminal_closes_a_running_step_waits_for_the_user_and_stays_so()
 {
    for closing in [false, true] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[tui_step(
                "talk",
                "claude-code",
                "FAKE_NO_REPLY Talk it over.",
                "",
            )])
            .await;
        let detail = setup.in_terminal_as(id, "talk", "running").await;
        let terminal_id = terminal_id(&detail, "talk");
        let session = session_id(&detail, "talk");
        setup.session_file_holds("FAKE_NO_REPLY").await;

        if closing {
            setup.close_terminal(&terminal_id).await;
        } else {
            setup.type_line(&terminal_id, "exit 0");
        }

        let detail = setup
            .wait_for(id, "the unit to wait for the user", |detail| {
                row(detail, "talk")["status"] == "waiting"
            })
            .await;
        assert_eq!(row(&detail, "talk")["waiting_for"], "user", "{closing}");
        assert_eq!(detail["status"], "waiting", "{closing}: {detail:#}");
        assert_eq!(setup.states(id, "talk"), ["running", "user"], "{closing}");

        // A turn its session still shows in progress is no agent at work:
        // nothing runs behind the Terminal.
        setup.append_to_claude_session(&session, &claude_tool_call_line(&session));
        tokio::time::sleep(Duration::from_millis(800)).await;
        let detail = setup.detail(id).await;
        assert_eq!(row(&detail, "talk")["status"], "waiting", "{closing}");
        assert_eq!(setup.states(id, "talk"), ["running", "user"], "{closing}");
    }
}

#[tokio::test]
async fn a_step_whose_session_says_nothing_of_how_its_agent_stopped_is_waiting_for_the_user() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step(
            "talk",
            "claude-code",
            "FAKE_UNKNOWN_TURN Talk it over.",
            "",
        )])
        .await;

    // The unknown turn counts as ended, as before the turn was read.
    let detail = setup.in_terminal_as(id, "talk", "waiting").await;

    assert_eq!(row(&detail, "talk")["waiting_for"], "user", "{detail:#}");
    assert_eq!(detail["status"], "waiting", "{detail:#}");
    assert_eq!(setup.states(id, "talk"), ["running", "user"]);
}

#[tokio::test]
async fn an_interactive_item_switches_between_running_and_waiting_without_moving_the_queue() {
    let setup = Setup::faked_limited(1).await;
    setup.git_init();
    let block = items_block(&[("t1", &[], "do t1 FAKE_NO_REPLY"), ("t2", &[], "do t2")]);
    let id = setup
        .run_interactive_parallel_items("claude-code", &block)
        .await;

    // t1 has the only place and its agent works on its prompt; t2 queues.
    let detail = setup
        .wait_for(id, "t1 to run in its Terminal", |detail| {
            let t1 = maybe_item(detail, "implement", "t1");
            t1["status"] == "running" && t1["terminal"].is_object() && t1["session"].is_object()
        })
        .await;
    let terminal = item_terminal_id(&detail, "implement", "t1");
    assert_eq!(
        maybe_item(&detail, "implement", "t1")["in_step_terminal"],
        true
    );
    setup.history_is(id, "implement/t2", &["queue"]).await;

    // t1's agent hands back, then works again: t2 stays in the queue.
    setup.type_line(&terminal, "reply handing back");
    setup.item_is(id, "t1", "waiting").await;
    settle().await;
    assert_eq!(
        item_statuses(&setup.detail(id).await, "implement"),
        ["waiting", "pending"]
    );
    setup.type_line(&terminal, "work");
    setup.item_is(id, "t1", "running").await;
    settle().await;
    assert_eq!(
        item_statuses(&setup.detail(id).await, "implement"),
        ["running", "pending"]
    );
    assert_eq!(setup.states(id, "implement/t2"), ["queue"]);

    // Ending t1 is what frees its place; its agent hands back first, and
    // the end waits for that last `user` to be recorded.
    setup.type_line(&terminal, "reply_marked the work of t1");
    setup.session_file_holds("the work of t1").await;
    setup
        .history_is(id, "implement/t1", &["running", "user", "running", "user"])
        .await;
    let (status, body) = setup.done_item(id, "implement", "t1").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup
        .wait_for(id, "t2 to be in its Terminal", |detail| {
            maybe_item(detail, "implement", "t2")["terminal"].is_object()
        })
        .await;
    let terminal = item_terminal_id(&detail, "implement", "t2");
    setup.item_is(id, "t2", "waiting").await;
    setup
        .say_and_end(id, "t2", &terminal, "the work of t2")
        .await;
    assert_eq!(setup.finished(id).await["status"], "done");
}

// --- Takeover, Reopen terminal, Resume and Conflict resolution with a status
// that alternates (milestone 6o, ticket #428, spec #424).

#[tokio::test]
async fn a_takeover_from_a_gate_goes_gate_user_running_and_counts_no_refusal() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("draft", "claude-code", "Write.", "gate: true")])
        .await;
    setup.waiting(id, "draft").await;
    assert_eq!(setup.states(id, "draft"), ["running", "gate"]);

    let (status, body) = setup.takeover(id, "draft").await;

    assert_eq!(status, StatusCode::CREATED, "{body}");
    let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    // The Terminal opens without a prompt: the user has the hand.
    let detail = setup.running_in(id, "draft", &terminal).await;
    assert_eq!(row(&detail, "draft")["status"], "waiting", "{detail:#}");
    assert_eq!(row(&detail, "draft")["waiting_for"], "user", "{detail:#}");
    assert_eq!(setup.states(id, "draft"), ["running", "gate", "user"]);

    // Then the signal decides: a Prompt typed in the Terminal makes it run.
    setup.type_line(&terminal, "work");
    let detail = setup.in_terminal_as(id, "draft", "running").await;
    assert_eq!(row(&detail, "draft")["waiting_for"], Value::Null);
    assert_eq!(detail["status"], "running", "{detail:#}");
    setup.type_line(&terminal, "reply handing back");
    setup.in_terminal_as(id, "draft", "waiting").await;

    // `gate` was followed by `user`, never by `running`: no refusal.
    let draft = setup.history(id, "draft");
    assert_eq!(
        setup.states(id, "draft"),
        ["running", "gate", "user", "running", "user"]
    );
    assert!(draft[1].is_followed_by(&draft[2]), "{draft:?}");
    let (_, raw) = setup.get(&format!("/api/workflows/{id}")).await;
    assert_eq!(row(&raw, "draft")["stats"]["gate_refusals"], 0, "{raw:#}");
}

#[tokio::test]
async fn reopen_terminal_starts_waiting_then_follows_the_agent_turn() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step(
            "talk",
            "claude-code",
            "Talk it over.",
            "permissions: edits",
        )])
        .await;
    setup.exit_source(id, "talk", "claude-code").await;

    let (status, body) = setup.reopen(id, "talk").await;

    assert_eq!(status, StatusCode::CREATED, "{body}");
    let reopened = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    let detail = setup.running_in(id, "talk", &reopened).await;
    assert_eq!(row(&detail, "talk")["status"], "waiting", "{detail:#}");

    setup.type_line(&reopened, "work");
    setup.in_terminal_as(id, "talk", "running").await;
    setup.type_line(&reopened, "reply the talk goes on");
    setup.in_terminal_as(id, "talk", "waiting").await;
    assert_eq!(
        setup.states(id, "talk"),
        ["running", "user", "running", "user"]
    );
}

/// A line of Claude Code's session that is no turn fact: appending it makes
/// the Source's file change, so it is indexed again, with no new fact.
fn claude_no_fact_line(session: &str) -> String {
    json!({ "type": "summary", "summary": "x", "leafUuid": "p1", "sessionId": session }).to_string()
}

/// The ways to open a unit's Terminal without a prompt.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Reopening {
    ReopenTerminal,
    Takeover,
    /// The `ReopenTerminal` action of Resume.
    Resume,
}

#[tokio::test]
async fn a_unit_reopened_without_a_prompt_on_a_session_stopped_mid_turn_stays_waiting_until_a_new_fact()
 {
    for way in [
        Reopening::ReopenTerminal,
        Reopening::Takeover,
        Reopening::Resume,
    ] {
        let setup = Setup::faked().await;
        let step = if way == Reopening::Takeover {
            step_with("talk", "claude-code", "Write.", "gate: true")
        } else {
            tui_step("talk", "claude-code", "Talk it over.", "permissions: edits")
        };
        let id = setup.run(&[step]).await;
        let detail = setup
            .waiting_with_terminal_or_gate(id, "talk", way == Reopening::Takeover)
            .await;
        let session = session_id(&detail, "talk");
        setup.replies("claude-code", &session, 1).await;
        let first_terminal = (way == Reopening::Resume).then(|| terminal_id(&detail, "talk"));
        match way {
            Reopening::ReopenTerminal => {
                setup.exit_source(id, "talk", "claude-code").await;
            }
            Reopening::Takeover => {}
            Reopening::Resume => {
                let (status, body) = setup.stop(id).await;
                assert_eq!(status, StatusCode::NO_CONTENT, "{way:?}: {body}");
            }
        }
        // The session stops in the middle of an Agent turn.
        setup.append_to_claude_session(&session, &claude_tool_call_line(&session));
        let terminal = match way {
            Reopening::ReopenTerminal | Reopening::Takeover => {
                let (status, body) = if way == Reopening::Takeover {
                    setup.takeover(id, "talk").await
                } else {
                    setup.reopen(id, "talk").await
                };
                assert_eq!(status, StatusCode::CREATED, "{way:?}: {body}");
                json_of(&body)["terminal_id"].as_str().unwrap().to_string()
            }
            Reopening::Resume => {
                let (status, body) = setup.resume(id).await;
                assert_eq!(status, StatusCode::NO_CONTENT, "{way:?}: {body}");
                let resumed = setup
                    .wait_for(id, "a new Terminal to run", |detail| {
                        let terminal = &row(detail, "talk")["terminal"];
                        terminal["state"] == "running"
                            && terminal["id"] != first_terminal.as_deref().unwrap()
                    })
                    .await;
                terminal_id(&resumed, "talk")
            }
        };
        setup.running_in(id, "talk", &terminal).await;
        let states = setup.states(id, "talk");

        // Indexed again, with no new fact: nobody works.
        setup.append_to_claude_session(&session, &claude_no_fact_line(&session));
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(
            row(&setup.detail(id).await, "talk")["status"],
            "waiting",
            "{way:?}"
        );
        assert_eq!(setup.states(id, "talk"), states, "{way:?}");

        // A new Prompt is a new fact: the agent works, then hands back.
        setup.type_line(&terminal, "work");
        setup.in_terminal_as(id, "talk", "running").await;
        setup.type_line(&terminal, "reply the talk goes on");
        setup.in_terminal_as(id, "talk", "waiting").await;
    }
}

#[tokio::test]
async fn a_clear_after_a_reopen_without_a_prompt_on_a_session_stopped_mid_turn_follows_the_new_session()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step(
            "talk",
            "claude-code",
            "Talk it over.",
            "permissions: edits",
        )])
        .await;
    let detail = setup.waiting_with_terminal(id, "talk").await;
    let first = session_id(&detail, "talk");
    setup.replies("claude-code", &first, 1).await;
    setup.exit_source(id, "talk", "claude-code").await;
    setup.append_to_claude_session(&first, &claude_tool_call_line(&first));
    let (status, body) = setup.reopen(id, "talk").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    setup.running_in(id, "talk", &terminal).await;

    // A /clear: the record of the first session says nothing of the new one,
    // whose Agent turn holds fewer turn facts.
    setup.type_line(&terminal, "session");
    setup
        .wait_for(id, "the step to follow the new session", |detail| {
            session_id_of(detail, "talk").is_some_and(|session| session != first)
        })
        .await;
    setup.type_line(&terminal, "work");

    setup.in_terminal_as(id, "talk", "running").await;
    setup.type_line(&terminal, "reply the talk goes on");
    setup.in_terminal_as(id, "talk", "waiting").await;
}

#[tokio::test]
async fn an_oh_my_pi_unit_reopened_without_a_prompt_on_a_session_stopped_mid_turn_stays_waiting_when_its_state_file_names_the_session()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step("talk", "omp", "Talk it over.", "")])
        .await;
    let detail = setup.waiting_with_terminal(id, "talk").await;
    let session = session_id(&detail, "talk");
    let first = terminal_id(&detail, "talk");
    setup.replies("omp", &session, 1).await;
    // The agent works, then the Source stops in the middle of its Agent turn.
    setup.type_line(&first, "work");
    setup.in_terminal_as(id, "talk", "running").await;
    setup.type_line(&first, "exit 0");
    setup
        .wait_for(id, "the Terminal to be exited", |detail| {
            row(detail, "talk")["terminal"]["state"] == "exited"
        })
        .await;
    setup.in_terminal_as(id, "talk", "waiting").await;

    // The resumed Source writes its state file, which names the session the
    // engine already holds with the Agent turn it stopped in.
    let (status, body) = setup.reopen(id, "talk").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    setup.running_in(id, "talk", &terminal).await;
    let states = setup.states(id, "talk");

    // Indexed again, with no new fact: nobody works.
    setup.append_to_omp_session(&session, r#"{"type":"title","title":"x"}"#);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(row(&setup.detail(id).await, "talk")["status"], "waiting");
    assert_eq!(setup.states(id, "talk"), states);

    // A new Prompt is a new fact: the agent works, then hands back.
    setup.type_line(&terminal, "work");
    setup.in_terminal_as(id, "talk", "running").await;
    setup.type_line(&terminal, "reply the talk goes on");
    setup.in_terminal_as(id, "talk", "waiting").await;
}

#[tokio::test]
async fn step_done_reopen_terminal_and_a_clear_work_while_the_agent_works() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            tui_step("talk", "claude-code", "FAKE_NO_REPLY Talk it over.", ""),
            step_with("last", "omp", "Finish.", "needs: [talk]"),
        ])
        .await;
    let detail = setup.in_terminal_as(id, "talk", "running").await;
    let terminal = terminal_id(&detail, "talk");
    let first = session_id(&detail, "talk");
    setup.type_line(&terminal, "reply_marked the agreed plan");
    setup.session_file_holds("the agreed plan").await;
    setup.in_terminal_as(id, "talk", "waiting").await;
    setup.type_line(&terminal, "work");
    setup.in_terminal_as(id, "talk", "running").await;
    let before = setup.hung_pids().len();

    // Reopen terminal while the agent works: the Terminal that runs the
    // session is the answer, no second process starts.
    let (status, body) = setup.reopen(id, "talk").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json_of(&body)["terminal_id"], terminal.as_str());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(setup.hung_pids().len(), before);
    assert_eq!(row(&setup.detail(id).await, "talk")["status"], "running");
    assert_eq!(setup.terminal_count().await, 1);

    // A /clear is followed while it works too.
    setup.type_line(&terminal, "session");
    let detail = setup
        .wait_for(id, "the step to follow the new session", |detail| {
            session_id_of(detail, "talk").is_some_and(|session| session != first)
        })
        .await;
    assert_ne!(session_id(&detail, "talk"), first);
    setup.type_line(&terminal, "work");
    setup.in_terminal_as(id, "talk", "running").await;
    setup
        .say_and_end_step(id, "talk", &terminal, "the new plan")
        .await;
    let done = setup.finished(id).await;
    assert_eq!(done["status"], "done", "{done:#}");
    assert_eq!(deliverable(&done, "talk"), "the new plan");
}

#[tokio::test]
async fn step_done_while_the_agent_works_hands_on_the_last_marked_reply_already_written() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            tui_step("talk", "claude-code", "FAKE_NO_REPLY Talk it over.", ""),
            step_with("last", "omp", "Finish.", "needs: [talk]"),
        ])
        .await;
    let detail = setup.in_terminal_as(id, "talk", "running").await;
    let terminal = terminal_id(&detail, "talk");
    setup.type_line(&terminal, "reply_marked the agreed plan");
    setup.session_file_holds("the agreed plan").await;
    setup.in_terminal_as(id, "talk", "waiting").await;
    setup.type_line(&terminal, "work");
    setup.in_terminal_as(id, "talk", "running").await;

    let (status, body) = setup.done(id, "talk").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let done = setup.finished(id).await;
    assert_eq!(done["status"], "done", "{done:#}");
    assert_eq!(deliverable(&done, "talk"), "the agreed plan");
    // Approve and Refuse stay refused, and so does a resume of the session
    // outside its Workflow, in both statuses.
    let (status, _) = setup.approve(id, "talk").await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn approve_refuse_and_a_resume_of_the_session_answer_409_while_the_agent_works() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step(
            "talk",
            "claude-code",
            "FAKE_NO_REPLY Talk it over.",
            "",
        )])
        .await;
    let detail = setup.in_terminal_as(id, "talk", "running").await;
    let session = session_id(&detail, "talk");

    let (status, body) = setup.approve(id, "talk").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = setup.refuse(id, "talk", "again").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = setup.resume_session("claude-code", &session).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains("in its Step terminal"), "{body}");
    assert_eq!(row(&setup.detail(id).await, "talk")["status"], "running");
}

#[tokio::test]
async fn a_stop_while_the_agent_works_is_recorded_running_and_the_resume_reopens_the_session_waiting()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step(
            "talk",
            "claude-code",
            "FAKE_NO_REPLY Talk it over.",
            "permissions: edits",
        )])
        .await;
    let detail = setup.in_terminal_as(id, "talk", "running").await;
    let session = session_id(&detail, "talk");
    let first = terminal_id(&detail, "talk");
    // Both switches are read back from the Archive: its last fact says the
    // agent works when the Stop comes.
    setup.type_line(&first, "reply the first answer");
    setup.in_terminal_as(id, "talk", "waiting").await;
    setup.type_line(&first, "work");
    setup.in_terminal_as(id, "talk", "running").await;

    let (status, body) = setup.stop(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let stopped = setup.stopped(id).await;
    assert_eq!(row(&stopped, "talk")["status"], "stopped", "{stopped:#}");
    assert_eq!(row(&stopped, "talk")["terminal"], Value::Null);
    assert_eq!(setup.stopped_from(id, "talk").as_deref(), Some("running"));
    assert_eq!(
        setup.states(id, "talk"),
        ["running", "user", "running", "stopped"]
    );

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let resumed = setup
        .wait_for(id, "the Terminal to be reopened", |detail| {
            let terminal = &row(detail, "talk")["terminal"];
            terminal["state"] == "running" && terminal["id"] != first.as_str()
        })
        .await;
    // The user has the hand: the session reopens, no prompt typed yet.
    assert_eq!(row(&resumed, "talk")["status"], "waiting", "{resumed:#}");
    assert_eq!(row(&resumed, "talk")["waiting_for"], "user");
    assert_eq!(session_id(&resumed, "talk"), session);
    assert_eq!(
        setup.states(id, "talk"),
        ["running", "user", "running", "stopped", "user"],
        "{resumed:#}"
    );
    // Then the signal decides again.
    let reopened = terminal_id(&resumed, "talk");
    setup.type_line(&reopened, "work");
    setup.in_terminal_as(id, "talk", "running").await;
}

#[tokio::test]
async fn a_resume_of_a_step_terminal_that_had_no_session_yet_opens_it_running_on_its_prompt() {
    use encordia_core::execution::StepStatus;
    let mut id = 0;
    let setup = Setup::faked_after(|conn, project_id| {
        let steps = [tui_step(
            "talk",
            "claude-code",
            "FAKE_NO_REPLY Talk it over.",
            "",
        )];
        let now = "2026-09-20T09:00:00Z".parse().unwrap();
        id = archive::create_workflow(
            conn,
            &archive::NewWorkflow {
                includes: Default::default(),
                project_id,
                template_name: "flow".to_string(),
                template_text: template_of(&steps),
                name: "left behind".to_string(),
                cwd: "/tmp".to_string(),
                workflow_inputs: Default::default(),
                start: None,
                steps: vec![archive::NewWorkflowStep {
                    step_id: "talk".to_string(),
                    source: "claude-code".to_string(),
                    input: None,
                }],
            },
            now,
        )
        .unwrap();
        archive::update_workflow_step(
            conn,
            &archive::StepUpdate {
                workflow_id: id,
                step_id: "talk".to_string(),
                status: StepStatus::Running,
                session_id: None,
                deliverable: None,
                failure: None,
                workflow_ends: false,
                taken_over: false,
                retried: false,
                item: None,
                diff: archive::DiffUpdate::default(),
                freeze: Vec::new(),
                state: None,
                clears_warning: false,
            },
            now,
        )
        .unwrap();
    })
    .await;
    setup.stopped(id).await;

    let (status, body) = setup.resume(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // A new Terminal on the step's prompt: its agent works on it.
    let resumed = setup.in_terminal_as(id, "talk", "running").await;
    assert_eq!(row(&resumed, "talk")["waiting_for"], Value::Null);
    assert_eq!(resumed["status"], "running", "{resumed:#}");
    assert_eq!(setup.terminal_count().await, 1);
}

impl Setup {
    /// Runs the conflicting items of [`Setup::run_conflicting_items`] with
    /// the items of `implement` run by Claude Code, to the end: `t2` failed
    /// on its unresolved conflict, `t3` pending. Returns the Workflow's id.
    async fn run_failed_resolution_on_claude_code(&self) -> i64 {
        let block = self.conflicting_block("");
        let marker = self.reply_marker("items", &block);
        self.write_template(
            "flow",
            &template_of(&[
                step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
                step_with(
                    "implement",
                    "claude-code",
                    "do implement",
                    "for_each: tickets\nparallel: true",
                ),
                step_with("review", "omp", "do review", "needs: [implement]"),
            ]),
        );
        let id = self.launch_ok(json!({ "name": "parallel run" })).await;
        self.wait_for_conflicting_items_merged(id, &self.repo).await;
        self.release_conflicting_item();
        let detail = self.finished(id).await;
        assert_eq!(
            item_statuses(&detail, "implement"),
            ["done", "failed", "pending", "done"],
            "{detail:#}"
        );
        id
    }
}

#[tokio::test]
async fn an_item_taken_over_after_a_conflict_is_running_without_being_in_resolution() {
    let setup = Setup::faked().await;
    setup.git_init();
    let id = setup.run_failed_resolution_on_claude_code().await;
    let worktree = setup.worktrees.join(id.to_string()).join("t2");

    let terminal = setup.take_over_t2(id).await;

    // Taken over: `waiting` for the user, its conflict resolution failed.
    let detail = setup.item_is(id, "t2", "waiting").await;
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["in_step_terminal"], true, "{t2:#}");
    assert_eq!(t2["conflict_resolution"]["state"], "failed", "{t2:#}");

    // The user's Prompt makes it run: it is not a resolution for all that.
    setup.type_line(&terminal, "work");
    let detail = setup.item_is(id, "t2", "running").await;
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["in_step_terminal"], true, "{t2:#}");
    assert_eq!(t2["conflict_resolution"]["state"], "failed", "{t2:#}");
    assert_eq!(
        setup
            .states(id, "implement/t2")
            .iter()
            .filter(|state| *state == "resolving")
            .count(),
        1,
        "{:?}",
        setup.states(id, "implement/t2")
    );

    // Its live Step diff keeps refreshing while it runs.
    std::fs::write(worktree.join("mine.txt"), "by hand\n").unwrap();
    let live = setup.item_diff_of(id, "implement", "t2").await;
    assert_eq!(live["state"], "live", "{live:#}");
    assert!(
        diff_paths(&live).contains(&"mine.txt".to_string()),
        "{live:#}"
    );
    std::fs::write(worktree.join("later.txt"), "more\n").unwrap();
    let live = setup.item_diff_of(id, "implement", "t2").await;
    assert!(
        diff_paths(&live).contains(&"later.txt".to_string()),
        "{live:#}"
    );
}

#[tokio::test]
async fn an_item_that_waits_for_a_place_records_queue_until_it_starts() {
    let setup = Setup::faked_limited(1).await;
    setup.git_init();
    let release = setup.release_path("t1");
    let block = items_block(&[
        ("t1", &[], &format!("do t1 {}", hold(&release))),
        ("t2", &[], "do t2"),
    ]);
    let id = setup.run_parallel_items(&block, "").await;
    setup.item_is(id, "t1", "running").await;

    // t2 is ready and has no place: it queues. t1 got its place at once and
    // never queued. The repeated step has no row of its own.
    let queued = setup.history_is(id, "implement/t2", &["queue"]).await;
    assert_eq!(queued[0].ended_at, None);
    assert_eq!(setup.states(id, "implement/t1"), ["running"]);
    assert!(setup.states(id, "implement").is_empty());

    std::fs::write(&release, "").unwrap();
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");

    // The queue interval ended where the item started running.
    let t2 = setup.history(id, "implement/t2");
    assert_eq!(setup.states(id, "implement/t2"), ["queue", "running"]);
    assert!(t2[0].is_followed_by(&t2[1]), "{t2:?}");
    assert!(t2[1].ended_at.is_some(), "{t2:?}");
    assert!(
        at(&maybe_item(&detail, "implement", "t2")["started_at"]) >= t2[0].started_at,
        "{t2:?}"
    );
}

#[tokio::test]
async fn stop_then_resume_closes_the_open_interval_into_stopped_and_resuming_opens_the_next() {
    // A killed step runs again.
    let setup = Setup::faked().await;
    let (marker, release) = setup.wait_until("work");
    let id = setup
        .run(&[step_with("work", "omp", &format!("{marker} Do it."), "")])
        .await;
    setup.hanging(1).await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let work = setup.history(id, "work");
    assert_eq!(setup.states(id, "work"), ["running", "stopped"]);
    assert!(work[0].is_followed_by(&work[1]), "{work:?}");
    assert_eq!(work[1].ended_at, None);

    std::fs::write(&release, "").unwrap();
    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(setup.finished(id).await["status"], "done");
    let work = setup.history(id, "work");
    assert_eq!(setup.states(id, "work"), ["running", "stopped", "running"]);
    assert!(work[1].is_followed_by(&work[2]), "{work:?}");
    assert!(work[2].ended_at.is_some(), "{work:?}");

    // A step stopped at its gate waits for it again.
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("draft", "omp", "Write.", "gate: true")])
        .await;
    setup.waiting(id, "draft").await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(setup.states(id, "draft"), ["running", "gate", "stopped"]);
    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let draft = setup.history(id, "draft");
    assert_eq!(
        setup.states(id, "draft"),
        ["running", "gate", "stopped", "gate"]
    );
    assert!(draft[2].is_followed_by(&draft[3]), "{draft:?}");
    assert_eq!(draft[3].ended_at, None);
}

#[tokio::test]
async fn a_takeover_records_a_user_interval_after_the_failed_one_that_only_closed() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with(
            "draft",
            "omp",
            "FAKE_EXIT_LATE Write.",
            "permissions: edits",
        )])
        .await;
    assert_eq!(setup.finished(id).await["status"], "failed");
    let failed = setup.history(id, "draft");
    assert_eq!(setup.states(id, "draft"), ["running"]);
    assert!(failed[0].ended_at.is_some(), "{failed:?}");

    let (status, body) = setup.takeover(id, "draft").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    setup.running_in(id, "draft", &terminal).await;

    let draft = setup.history(id, "draft");
    assert_eq!(setup.states(id, "draft"), ["running", "user"]);
    assert!(
        draft[0].ended_at.unwrap() <= draft[1].started_at,
        "{draft:?}"
    );
    assert_eq!(draft[1].ended_at, None);

    setup
        .say_and_end_step(id, "draft", &terminal, "the finished draft")
        .await;
    assert_eq!(setup.finished(id).await["status"], "done");
    let draft = setup.history(id, "draft");
    assert_eq!(draft.len(), 2);
    assert!(draft[1].ended_at.is_some(), "{draft:?}");
}

#[tokio::test]
async fn the_startup_stop_closes_the_open_intervals_and_opens_stopped_ones_in_the_same_write() {
    use encordia_core::execution::StepStatus::{self, Done, Pending, Running, Waiting};
    let ids = std::cell::RefCell::new(Vec::new());
    let setup = Setup::faked_after(|conn, project| {
        let mut seed = |name: &str, statuses: &[(&str, StepStatus)], interactive: &[&str]| {
            ids.borrow_mut().push(seed_workflow(
                conn,
                project,
                name,
                statuses,
                interactive,
                false,
            ));
        };
        seed(
            "running",
            &[("a", Done), ("b", Running), ("c", Pending)],
            &[],
        );
        seed("waiting", &[("a", Waiting), ("b", Pending)], &[]);
        seed("talking", &[("talk", Waiting), ("b", Pending)], &["talk"]);
    })
    .await;
    let ids = ids.into_inner();
    let (running, waiting, talking) = (ids[0], ids[1], ids[2]);
    setup.stopped(running).await;
    setup.stopped(waiting).await;
    setup.stopped(talking).await;

    for (id, unit, before) in [
        (running, "b", "running"),
        (waiting, "a", "gate"),
        (talking, "talk", "user"),
    ] {
        let states = setup.history(id, unit);
        assert_eq!(setup.states(id, unit), [before, "stopped"], "{unit}");
        assert!(states[0].is_followed_by(&states[1]), "{unit}: {states:?}");
        assert_eq!(states[1].ended_at, None, "{unit}");
    }
    // Done and pending units have nothing to stop.
    assert!(setup.states(running, "a").is_empty());
    assert!(setup.states(running, "c").is_empty());
}

#[tokio::test]
async fn a_workflow_with_no_status_history_stops_resumes_and_finishes_as_before() {
    use encordia_core::execution::StepStatus::{Pending, Waiting};
    let mut id = 0;
    let setup = Setup::faked_after(|conn, project| {
        id = seed_workflow(
            conn,
            project,
            "migrated",
            &[("draft", Waiting), ("last", Pending)],
            &[],
            false,
        );
        // What a Workflow launched before schema v12 holds.
        conn.execute("DELETE FROM workflow_unit_states", [])
            .unwrap();
    })
    .await;
    let stopped = setup.stopped(id).await;
    assert_eq!(stopped["stop_reason"], "serve");

    let (status, body) = setup.resume(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let resumed = setup.detail(id).await;
    assert_eq!(row(&resumed, "draft")["waiting_for"], "gate");
    let draft = setup.history(id, "draft");
    assert_eq!(setup.states(id, "draft"), ["stopped", "gate"]);
    assert!(draft[0].is_followed_by(&draft[1]), "{draft:?}");

    let (status, body) = setup.approve(id, "draft").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(setup.finished(id).await["status"], "done");
}

#[tokio::test]
async fn stopping_a_repeated_step_stops_its_items_rows_and_the_step_has_none() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("t1");
    let block = items_block(&[
        ("t1", &[], &format!("do t1 {}", hold(&release))),
        ("t2", &["t1"], "do t2"),
    ]);
    let id = setup.run_parallel_items(&block, "").await;
    setup.item_is(id, "t1", "running").await;
    setup.hanging(1).await;

    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup.stopped(id).await;

    let t1 = setup.history(id, "implement/t1");
    assert_eq!(setup.states(id, "implement/t1"), ["running", "stopped"]);
    assert!(t1[0].is_followed_by(&t1[1]), "{t1:?}");
    assert_eq!(t1[1].ended_at, None);
    // t2 is pending, and the repeated step has no row of its own.
    assert!(setup.states(id, "implement/t2").is_empty());
    assert!(setup.states(id, "implement").is_empty());
}

// --- Cancel a stopped or failed Workflow (milestone 6g, ticket #240, spec
// #238, ADR 0021).

impl Setup {
    /// `POST /api/workflows/{id}/cancel`.
    async fn cancel(&self, id: i64) -> (StatusCode, String) {
        self.send("POST", &format!("/api/workflows/{id}/cancel"), None)
            .await
    }

    /// What the step `step` (a step that does not repeat) was doing when it
    /// was stopped, as the Archive recorded it.
    fn stopped_from(&self, id: i64, step: &str) -> Option<String> {
        let conn = archive::open_read_only(&self.db_path).unwrap();
        conn.query_row(
            "SELECT stopped_from FROM workflow_steps WHERE workflow_id = ?1 AND step_id = ?2",
            rusqlite::params![id, step],
            |row| row.get(0),
        )
        .unwrap()
    }

    /// Every row of the Workflow's Status history in write order: the unit
    /// (`step`, or `step/item`), its state, its start and its end.
    fn all_intervals(&self, id: i64) -> Vec<(String, String, String, Option<String>)> {
        let conn = archive::open_read_only(&self.db_path).unwrap();
        let mut statement = conn
            .prepare(
                "SELECT step_id, item_id, state, started_at, ended_at FROM workflow_unit_states
                 WHERE workflow_id = ?1 ORDER BY rowid",
            )
            .unwrap();
        statement
            .query_map([id], |row| {
                let step: String = row.get(0)?;
                let item: Option<String> = row.get(1)?;
                Ok((
                    item.map_or(step.clone(), |item| format!("{step}/{item}")),
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    }

    /// The status `GET /api/projects/{id}/workflows` lists for Workflow `id`.
    async fn listed_status(&self, id: i64) -> Value {
        self.workflows()
            .await
            .as_array()
            .unwrap()
            .iter()
            .find(|workflow| workflow["id"] == id)
            .unwrap_or_else(|| panic!("workflow {id} is not listed"))["status"]
            .clone()
    }
}

/// A Workflow of one step that hangs, then stopped by the user.
async fn stopped_workflow(setup: &Setup) -> i64 {
    // Counted before the run: the fake may record its pid before `run` returns.
    let already_hung = setup.hung_pids().len();
    let id = setup
        .run(&[step_with("hang", "omp", "do it FAKE_HANG", "")])
        .await;
    setup.hanging(already_hung + 1).await;
    let (status, body) = setup.stop(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup.stopped(id).await;
    id
}

#[tokio::test]
async fn cancelling_a_stopped_or_failed_workflow_records_only_its_cancellation_date() {
    let setup = Setup::faked().await;
    let stopped = stopped_workflow(&setup).await;
    let failed = setup
        .run(&[step_with("only", "omp", "do it FAKE_EXIT_3", "")])
        .await;
    assert_eq!(setup.finished(failed).await["status"], "failed");

    for (name, id) in [("stopped", stopped), ("failed", failed)] {
        let before = setup.detail(id).await;
        assert_eq!(before["cancelled_at"], Value::Null, "{name}");
        let intervals = setup.all_intervals(id);
        assert!(!intervals.is_empty(), "{name}");

        let (status, body) = setup.cancel(id).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{name}: {body}");
        let after = setup.detail(id).await;
        assert_eq!(after["status"], "cancelled", "{name}: {after:#}");
        assert_eq!(setup.listed_status(id).await, "cancelled", "{name}");
        assert!(
            at(&after["cancelled_at"]) >= at(&after["ended_at"]),
            "{name}"
        );
        // Nothing else moved: stop reason, end date, failures, statuses and
        // the header figures (cost, time, Waiting time) are as they were;
        // only what the rows offer is gone.
        let mut expected = before.clone();
        expected["status"] = json!("cancelled");
        expected["cancelled_at"] = after["cancelled_at"].clone();
        for step in expected["steps"].as_array_mut().unwrap() {
            step["can_retry"] = json!(false);
            step["can_take_over"] = json!(false);
        }
        assert_eq!(after, expected, "{name}");
        // The Status history: the same rows, none left open, none added.
        let closed = setup.all_intervals(id);
        assert_eq!(closed.len(), intervals.len(), "{name}");
        assert!(
            closed.iter().all(|(_, _, _, ended)| ended.is_some()),
            "{name}: {closed:?}"
        );
    }
    assert_eq!(setup.detail(stopped).await["stop_reason"], "user");
    assert_eq!(setup.detail(failed).await["stop_reason"], Value::Null);
}

#[tokio::test]
async fn cancelling_a_done_or_already_cancelled_workflow_answers_409_and_an_unknown_one_404() {
    let setup = Setup::faked().await;
    let done = setup.run(&[step_with("only", "omp", "do it", "")]).await;
    assert_eq!(setup.finished(done).await["status"], "done");
    let failed = setup
        .run(&[step_with("only", "omp", "do it FAKE_EXIT_3", "")])
        .await;
    setup.finished(failed).await;
    assert_eq!(setup.cancel(failed).await.0, StatusCode::NO_CONTENT);

    let before = setup.detail(done).await;
    let (status, body) = setup.cancel(done).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body, "the workflow is done");
    assert_eq!(setup.detail(done).await, before);

    let before = setup.detail(failed).await;
    let (status, body) = setup.cancel(failed).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body, "the workflow is already cancelled");
    assert_eq!(setup.detail(failed).await, before);

    for segment in [(failed + 100).to_string(), "abc".into(), "-1".into()] {
        let (status, _) = setup
            .send("POST", &format!("/api/workflows/{segment}/cancel"), None)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{segment}");
    }
}

#[tokio::test]
async fn cancelling_a_workflow_the_archive_shows_waiting_but_the_engine_does_not_run_records_its_stop_and_cancel()
 {
    // A Stop whose write failed leaves such a Workflow: out of the engine,
    // still `waiting` in the Archive. Stop no longer reaches it; Cancel
    // must still close it.
    let setup = Setup::faked().await;
    let id = setup.seed_waiting(
        &[step_with("draft", "omp", "Write.", "gate: true")],
        "draft",
        false,
    );
    assert_eq!(setup.detail(id).await["status"], "waiting");

    let (status, body) = setup.cancel(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let after = setup.detail(id).await;
    assert_eq!(after["status"], "cancelled", "{after:#}");
    assert_eq!(after["stop_reason"], "user");
    assert_eq!(after["steps"][0]["status"], "stopped");
    assert_eq!(setup.stopped_from(id, "draft").as_deref(), Some("waiting"));
    assert_eq!(after["ended_at"], after["cancelled_at"]);
    assert!(
        setup
            .all_intervals(id)
            .iter()
            .all(|(_, _, _, ended)| ended.is_some())
    );
}

#[tokio::test]
async fn cancelling_a_running_workflow_kills_its_process_and_a_waiting_one_closes_its_terminal() {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                tui_step("talk", source, "Talk it over.", ""),
                step_with("hang", "omp", "do it FAKE_HANG", ""),
                step_with("last", "omp", "Finish.", "needs: [talk]"),
            ])
            .await;
        setup.waiting_with_terminal(id, "talk").await;
        // The interactive fake and the autonomous one.
        let pids = setup.hanging(2).await;
        let mut events = setup.events().await;

        let (status, body) = setup.cancel(id).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");
        // Both processes are gone when the answer comes.
        assert!(pids.iter().all(|pid| !is_alive(*pid)), "{source}: {pids:?}");
        assert_eq!(setup.get("/api/terminals").await.1, json!([]), "{source}");
        let detail = setup.detail(id).await;
        assert_eq!(detail["status"], "cancelled", "{source}: {detail:#}");
        assert_eq!(setup.listed_status(id).await, "cancelled", "{source}");
        assert_eq!(detail["stop_reason"], "user", "{source}");
        assert!(at(&detail["ended_at"]) >= at(&detail["started_at"]));
        assert_eq!(detail["cancelled_at"], detail["ended_at"], "{source}");
        for stopped in ["talk", "hang"] {
            let step = row(&detail, stopped);
            assert_eq!(step["status"], "stopped", "{source}/{stopped}");
            assert!(at(&step["ended_at"]) >= at(&step["started_at"]));
        }
        assert_eq!(row(&detail, "talk")["terminal"], Value::Null, "{source}");
        assert_eq!(row(&detail, "last")["status"], "pending", "{source}");
        assert_eq!(
            setup.stopped_from(id, "talk"),
            Some("waiting".to_string()),
            "{source}"
        );
        assert_eq!(
            setup.stopped_from(id, "hang"),
            Some("running".to_string()),
            "{source}"
        );
        // The Cancel is announced once it is written.
        assert_eq!(
            next_workflow_change(&mut events).await,
            json!({ "workflow_id": id, "project_id": setup.project_id }),
            "{source}"
        );
        // Nothing starts or changes afterwards, and nothing can run again.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(setup.detail(id).await, detail, "{source}");
        let (status, body) = setup.resume(id).await;
        assert_eq!(status, StatusCode::CONFLICT, "{source}");
        assert_eq!(body, "the workflow is cancelled", "{source}");
    }
}

#[tokio::test]
async fn cancelling_a_workflow_waiting_for_its_gate_stops_it_and_a_second_cancel_is_refused() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("draft", "omp", "Write.", "gate: true")])
        .await;
    setup.waiting(id, "draft").await;

    let (status, body) = setup.cancel(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "cancelled", "{detail:#}");
    assert_eq!(detail["stop_reason"], "user");
    assert_eq!(row(&detail, "draft")["status"], "stopped");
    assert_eq!(setup.stopped_from(id, "draft"), Some("waiting".to_string()));
    // Its gate cannot be decided any more.
    assert_eq!(setup.approve(id, "draft").await.0, StatusCode::CONFLICT);
    let (status, body) = setup.cancel(id).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body, "the workflow is already cancelled");
}

#[tokio::test]
async fn cancelling_an_active_workflow_leaves_no_interval_open_none_added_and_the_figures_of_a_stop()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("hang", "omp", "do it FAKE_HANG", ""),
            step_with("draft", "omp", "Write.", "gate: true"),
        ])
        .await;
    setup.hanging(1).await;
    setup.waiting(id, "draft").await;
    assert_eq!(setup.states(id, "hang"), ["running"]);
    assert_eq!(setup.states(id, "draft"), ["running", "gate"]);
    let before = setup.all_intervals(id);

    let (status, body) = setup.cancel(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // The same rows, each closed: no `stopped` interval, not even an empty
    // one, and none left open.
    let after = setup.all_intervals(id);
    assert_eq!(after.len(), before.len(), "{after:?}");
    assert!(
        after
            .iter()
            .all(|(_, state, _, ended)| state != "stopped" && ended.is_some()),
        "{after:?}"
    );
    let (status, detail) = setup.get(&format!("/api/workflows/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    // The Workflow's window ends at its end date: nothing counts as stopped.
    assert_eq!(detail["stats"]["waiting"]["stopped_ms"], 0, "{detail:#}");
    assert_eq!(
        detail["stats"]["elapsed_ms"],
        (at(&detail["ended_at"]) - at(&detail["started_at"])).num_milliseconds()
    );
}

#[tokio::test]
async fn cancelling_freezes_the_diff_of_a_running_step_and_of_one_waiting_for_the_user() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("work");
    let work = format!("do work {}", hold(&release));
    let id = setup
        .run(&[
            step_with("work", "omp", &work, ""),
            tui_step("talk", "omp", "Talk it over.", ""),
        ])
        .await;
    setup.waiting_with_terminal(id, "talk").await;
    setup
        .wait_for(id, "the step to run with its session", |detail| {
            let work = row(detail, "work");
            work["status"] == "running" && work["session"].is_object()
        })
        .await;
    std::fs::write(setup.repo.join("left.txt"), "left\n").unwrap();
    assert_eq!(setup.diff_of(id, "work").await["state"], "live");
    assert_eq!(setup.diff_of(id, "talk").await["state"], "live");

    let (status, body) = setup.cancel(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    for step in ["work", "talk"] {
        let frozen = setup.diff_of(id, step).await;
        assert_eq!(frozen["state"], "frozen", "{step}: {frozen:#}");
        assert!(
            diff_paths(&frozen).contains(&"left.txt".to_string()),
            "{step}: {frozen:#}"
        );
    }
    // Whatever the directory does next, the Archive's text is read.
    let frozen = setup.diff_of(id, "work").await;
    std::fs::write(setup.repo.join("after.txt"), "later\n").unwrap();
    assert_eq!(setup.diff_of(id, "work").await, frozen);
}

#[tokio::test]
async fn cancelling_a_running_workflow_keeps_its_items_worktrees_and_frees_its_places() {
    let setup = Setup::faked_limited(1).await;
    setup.git_init();
    let release = setup.release_path("t1");
    let block = items_block(&[(
        "t1",
        &[],
        &format!("do t1 {} FAKE_COMMIT=a.txt:one", hold(&release)),
    )]);
    let first = setup.run_parallel_items(&block, "").await;
    setup
        .wait_for(first, "t1 to run in its worktree", |detail| {
            let t1 = maybe_item(detail, "implement", "t1");
            t1["status"] == "running" && t1["worktree"].is_string()
        })
        .await;
    let worktrees = setup.worktree_paths();
    let branches = setup.encordia_branches();
    assert_eq!(branches, [format!("encordia/{first}/t1")]);
    // The only place is taken: the second Workflow's item queues.
    let second = setup.run_parallel_items(&block, "").await;
    setup
        .wait_for(second, "its items to be frozen", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "pending"
        })
        .await;
    settle().await;
    assert_eq!(
        item_statuses(&setup.detail(second).await, "implement"),
        ["pending"]
    );

    let (status, body) = setup.cancel(first).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    // The worktree and branch of the cancelled item stay.
    assert!(
        worktrees
            .iter()
            .all(|path| setup.worktree_paths().contains(path))
    );
    assert!(
        setup
            .encordia_branches()
            .contains(&format!("encordia/{first}/t1"))
    );
    let cancelled = setup.detail(first).await;
    let t1 = item_row(&cancelled, "implement", "t1");
    assert_eq!(t1["status"], "stopped");
    assert_eq!(t1["branch"], format!("encordia/{first}/t1"));
    assert!(t1["worktree"].is_string());
    // The place is free: the other Workflow's item starts.
    setup
        .wait_for(second, "the queued item to start", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "running"
        })
        .await;
}

#[tokio::test]
async fn resume_retry_and_takeover_of_a_cancelled_workflow_answer_409_cancelled_and_its_rows_offer_nothing()
 {
    let setup = Setup::faked().await;
    let stopped = stopped_workflow(&setup).await;
    let failed = setup
        .run(&[step_with("only", "omp", "do it FAKE_EXIT_LATE", "")])
        .await;
    let before_cancel = setup.finished(failed).await;
    assert_eq!(row(&before_cancel, "only")["can_retry"], true);
    assert_eq!(row(&before_cancel, "only")["can_take_over"], true);
    let block = items_block(&[("t1", &[], "do t1 FAKE_EXIT_LATE")]);
    let items = setup.run_items(&block, "").await;
    let before_cancel = setup.finished(items).await;
    assert_eq!(
        item_row(&before_cancel, "implement", "t1")["can_retry"],
        true
    );
    assert_eq!(
        item_row(&before_cancel, "implement", "t1")["can_take_over"],
        true
    );
    for id in [stopped, failed, items] {
        let (status, body) = setup.cancel(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }

    let refused = "the workflow is cancelled";
    let terminals_before = setup.terminal_count().await;
    for (id, what, (status, body)) in [
        (
            stopped,
            "resume of a stopped one",
            setup.resume(stopped).await,
        ),
        (failed, "resume of a failed one", setup.resume(failed).await),
        (failed, "retry", setup.retry(failed, "only").await),
        (failed, "takeover", setup.takeover(failed, "only").await),
        (
            items,
            "retry of an item",
            setup.retry_item(items, "implement", "t1").await,
        ),
        (
            items,
            "takeover of an item",
            setup.takeover_item(items, "implement", "t1").await,
        ),
    ] {
        assert_eq!(status, StatusCode::CONFLICT, "{what}: {body}");
        assert_eq!(body, refused, "{what} of {id}");
    }
    assert_eq!(setup.terminal_count().await, terminals_before);

    // The rows offer neither, and the steps are as the Cancel found them.
    let failed_detail = setup.detail(failed).await;
    assert_eq!(row(&failed_detail, "only")["status"], "failed");
    assert_eq!(row(&failed_detail, "only")["can_retry"], false);
    assert_eq!(row(&failed_detail, "only")["can_take_over"], false);
    let items_detail = setup.detail(items).await;
    let t1 = item_row(&items_detail, "implement", "t1");
    assert_eq!(t1["status"], "failed");
    assert_eq!(t1["can_retry"], false);
    assert_eq!(t1["can_take_over"], false);

    // Nothing else is opened for it: its steps keep their current 409s.
    for (status, _) in [
        setup.approve(stopped, "hang").await,
        setup.reopen(stopped, "hang").await,
    ] {
        assert_eq!(status, StatusCode::CONFLICT);
    }
    assert_eq!(
        row(&setup.detail(stopped).await, "hang")["status"],
        "stopped"
    );
}

#[tokio::test]
async fn a_cancel_and_a_retry_of_the_same_failed_workflow_sent_at_once_never_leave_it_half_cancelled_half_running()
 {
    for _ in 0..5 {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[step_with("only", "omp", "do it FAKE_EXIT_3", "")])
            .await;
        setup.finished(id).await;

        let ((cancel, cancel_body), (retry, retry_body)) =
            tokio::join!(setup.cancel(id), setup.retry(id, "only"));
        settle().await;

        let detail = setup.detail(id).await;
        let step = row(&detail, "only");
        // Whichever came first, the Workflow is whole: cancelled and never
        // running, or retried (it fails again) and not cancelled, the Cancel
        // then refused while it ran or accepted once it was over. A Cancel
        // that comes after an accepted Retry meets a running Workflow: it
        // stops it first, so the step is `stopped` (or `failed` again when
        // the retried process had already exited); a Cancel that comes
        // first leaves the step as it was, `failed`, and the Retry is refused.
        match detail["status"].as_str().unwrap() {
            "cancelled" => {
                assert_eq!(cancel, StatusCode::NO_CONTENT, "{cancel_body}");
                assert!(detail["cancelled_at"].is_string());
                if retry == StatusCode::CONFLICT {
                    assert_eq!(step["status"], "failed", "{detail:#}");
                } else {
                    assert_eq!(retry, StatusCode::NO_CONTENT, "{retry_body}");
                    match step["status"].as_str().unwrap() {
                        "failed" => {}
                        "stopped" => assert_eq!(detail["stop_reason"], "user", "{detail:#}"),
                        other => panic!("{other}: {detail:#}"),
                    }
                }
            }
            other => {
                assert_eq!(other, "failed", "{detail:#}");
                assert_eq!(cancel, StatusCode::CONFLICT, "{cancel_body}");
                assert_eq!(retry, StatusCode::NO_CONTENT, "{retry_body}");
                assert_eq!(detail["cancelled_at"], Value::Null);
            }
        }
        if detail["status"] == "cancelled" && retry == StatusCode::CONFLICT {
            assert_eq!(retry_body, "the workflow is cancelled");
            assert_eq!(step["earlier_sessions"], json!([]), "{detail:#}");
        }
    }
}

#[tokio::test]
async fn the_session_of_a_cancelled_workflows_step_resumes_as_a_launched_session_and_keeps_its_badge()
 {
    for source in ["omp", "claude-code"] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[
                step_with("fine", source, "do fine", ""),
                step_with("empty", source, "do it FAKE_NO_REPLY", "needs: [fine]"),
            ])
            .await;
        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "failed", "{source}: {detail:#}");
        let (status, body) = setup.cancel(id).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{source}: {body}");

        for step in ["fine", "empty"] {
            let session = session_id(&detail, step);
            setup.session_archived(source, &session).await;

            let (status, body) = setup.resume_session(source, &session).await;

            assert_eq!(status, StatusCode::CREATED, "{source}/{step}: {body}");
            assert!(setup.is_launched(source, &session).await, "{source}/{step}");
            let (_, archived) = setup
                .get(&format!("/api/sessions/{source}/{session}"))
                .await;
            assert_eq!(
                archived["workflow"],
                json!({ "id": id, "name": detail["name"], "step_id": step, "item_id": null }),
                "{source}/{step}"
            );
        }
    }
}

#[tokio::test]
async fn cancelling_keeps_the_worktrees_and_branches_of_parallel_items() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("t1");
    let block = items_block(&[(
        "t1",
        &[],
        &format!("do t1 {} FAKE_COMMIT=a.txt:one", hold(&release)),
    )]);
    let id = setup.run_parallel_items(&block, "").await;
    setup
        .wait_for(id, "t1 to run in its worktree", |detail| {
            let t1 = maybe_item(detail, "implement", "t1");
            t1["status"] == "running" && t1["worktree"].is_string()
        })
        .await;
    assert_eq!(setup.stop(id).await.0, StatusCode::NO_CONTENT);
    let stopped = setup.stopped(id).await;
    let worktrees = setup.worktree_paths();
    let branches = setup.encordia_branches();
    assert_eq!(branches, [format!("encordia/{id}/t1")]);

    let (status, body) = setup.cancel(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(setup.worktree_paths(), worktrees);
    assert_eq!(setup.encordia_branches(), branches);
    let cancelled = setup.detail(id).await;
    let t1 = item_row(&cancelled, "implement", "t1");
    assert_eq!(
        t1["worktree"],
        item_row(&stopped, "implement", "t1")["worktree"]
    );
    assert_eq!(t1["branch"], format!("encordia/{id}/t1"));
}

#[tokio::test]
async fn cancelling_sends_a_workflow_change_event() {
    let setup = Setup::faked().await;
    let id = stopped_workflow(&setup).await;
    let mut events = setup.events().await;

    let (status, _) = setup.cancel(id).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    assert_eq!(
        next_event(&mut events).await,
        (
            "workflow-change".to_string(),
            json!({ "workflow_id": id, "project_id": setup.project_id })
        )
    );
}

#[tokio::test]
async fn a_cancel_sent_while_the_stop_is_still_ending_its_processes_is_accepted() {
    // The process ignores SIGTERM and the grace before SIGKILL is out of
    // reach: the Stop ends only when the test kills the process itself.
    let setup = Setup::start_graced(Duration::from_secs(3600)).await;
    let id = setup
        .run(&[step_with("stubborn", "omp", "do it FAKE_STUBBORN", "")])
        .await;
    let pids = setup.hanging(1).await;

    let stopping = setup.stop(id);
    let cancelling = async {
        setup.stopped(id).await;
        assert!(pids.iter().all(|pid| is_alive(*pid)));
        let accepted = setup.cancel(id).await;
        for pid in &pids {
            // SAFETY: only sends SIGKILL to the fake's process group.
            unsafe { libc::killpg(*pid, libc::SIGKILL) };
        }
        accepted
    };
    let ((stop_status, _), (cancel_status, cancel_body)) = tokio::join!(stopping, cancelling);

    assert_eq!(stop_status, StatusCode::NO_CONTENT);
    assert_eq!(cancel_status, StatusCode::NO_CONTENT, "{cancel_body}");
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "cancelled", "{detail:#}");
    assert_eq!(detail["stop_reason"], "user");
}

#[tokio::test]
async fn a_serve_restart_leaves_a_cancelled_workflow_as_it_is() {
    use encordia_core::execution::StepStatus::{Failed, Pending, Running, Stopped};
    let ids = std::cell::RefCell::new(Vec::new());
    let setup = Setup::faked_after(|conn, project| {
        let mut seed =
            |name: &str, statuses: &[(&str, encordia_core::execution::StepStatus)], ended| {
                ids.borrow_mut()
                    .push(seed_workflow(conn, project, name, statuses, &[], ended));
            };
        seed("stopped", &[("a", Stopped), ("b", Pending)], true);
        seed("failed", &[("a", Failed), ("b", Pending)], true);
        // Still in progress: the engine stops it at startup, which tells the
        // test the startup stop ran.
        seed("running", &[("a", Running), ("b", Pending)], false);
        conn.execute(
            "UPDATE workflows SET stop_reason = 'user' WHERE name = 'stopped'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE workflows SET cancelled_at = '2026-09-20T12:00:00Z'
             WHERE name IN ('stopped', 'failed')",
            [],
        )
        .unwrap();
    })
    .await;
    let ids = ids.into_inner();
    let (stopped, failed, running) = (ids[0], ids[1], ids[2]);

    setup.stopped(running).await;

    for (id, reason) in [(stopped, json!("user")), (failed, Value::Null)] {
        let detail = setup.detail(id).await;
        assert_eq!(detail["status"], "cancelled", "{detail:#}");
        assert_eq!(detail["stop_reason"], reason);
        assert_eq!(detail["cancelled_at"], "2026-09-20T12:00:00Z");
        assert_eq!(setup.listed_status(id).await, "cancelled");
    }
    assert!(setup.detail(failed).await["ended_at"].is_string());
}

// --- Interactive OpenCode steps, Takeover and Reopen terminal (milestone 9c,
// ticket #277): the step Terminal runs `opencode mini` on the session
// encordia chose and follows only that session.

#[tokio::test]
async fn an_interactive_opencode_step_gets_its_prompt_in_one_argument_even_when_it_starts_with_a_dash()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step(
            "talk",
            "opencode",
            "\"--model=x it's \\\"quoted\\\"\"",
            "",
        )])
        .await;

    let detail = setup.waiting_with_terminal(id, "talk").await;

    // The fake refuses any argument it does not know: the prompt came
    // attached to `--prompt=` and was recorded as written.
    let replies = setup
        .replies("opencode", &session_id(&detail, "talk"), 1)
        .await;
    let reply = replies.last().unwrap();
    assert!(
        step_part(reply).starts_with("--model=x it's \"quoted\""),
        "{reply}"
    );
}

#[tokio::test]
async fn a_session_begun_with_new_in_an_opencode_step_terminal_is_observed_not_the_steps_and_step_done_reads_only_the_steps()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step("talk", "opencode", "FAKE_NO_REPLY talk", "")])
        .await;
    // Its agent never handed back: the step is `running`.
    let detail = setup.in_terminal_as(id, "talk", "running").await;
    let terminal_id = terminal_id(&detail, "talk");
    let session = session_id(&detail, "talk");
    setup.session_file_holds("FAKE_NO_REPLY talk").await;

    // The user starts a new session and has the agent give the Deliverable
    // there.
    setup.type_line(&terminal_id, "session");
    setup.session_file_holds("new session ses_").await;
    let deadline = Instant::now() + Duration::from_secs(20);
    let other = loop {
        let (_, all) = setup.get("/api/sessions").await;
        let other = all
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["source"] == "opencode" && row["session_id"] != session.as_str());
        if let Some(other) = other {
            break other.clone();
        }
        assert!(Instant::now() < deadline, "the new session is not indexed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    let (status, body) = setup.done(id, "talk").await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains(ASK_FOR_DELIVERABLE), "{body}");
    let still = setup.detail(id).await;
    // The new session's end of turn is not the step's: it goes on working.
    assert_eq!(row(&still, "talk")["status"], "running");
    assert_eq!(session_id(&still, "talk"), session);
    let terminal = setup.terminal(&terminal_id).await;
    assert_eq!(terminal["current_session"], session.as_str());
    assert_eq!(terminal["previous_sessions"], json!([]));
    // The new session is an observed one: no Workflow badge, not Launched.
    assert_eq!(other["workflow"], Value::Null, "{other}");
    assert_eq!(other["launched"], false, "{other}");
    let (_, all) = setup.get("/api/sessions").await;
    let step_session = all
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["session_id"] == session.as_str())
        .unwrap();
    assert_eq!(
        step_session["workflow"],
        json!({ "id": id, "name": still["name"], "step_id": "talk", "item_id": null })
    );
}

#[tokio::test]
async fn reopen_terminal_resumes_the_session_of_an_opencode_step_with_no_prompt_and_no_auto() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step("talk", "opencode", "Talk it over.", "")])
        .await;
    let first = setup.exit_source(id, "talk", "opencode").await;
    let session = session_id(&setup.detail(id).await, "talk");

    let (status, body) = setup.reopen(id, "talk").await;

    assert_eq!(status, StatusCode::CREATED, "{body}");
    let reopened = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    assert_ne!(reopened, first);
    let detail = setup.running_in(id, "talk", &reopened).await;
    assert_eq!(row(&detail, "talk")["waiting_for"], "user");
    assert_eq!(session_id(&detail, "talk"), session);
    // The exited Terminal the step left behind is closed.
    let (status, _) = setup.get(&format!("/api/terminals/{first}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The fake refuses a resume with a prompt, `--auto`, a fork or `-c`.
    setup.type_line(&reopened, "args");
    let replies = setup.replies("opencode", &session, 2).await;
    assert_eq!(
        replies.last().unwrap(),
        &format!("args: mini --standalone --session {session} --model p/m-talk#low")
    );

    // Reopen again while it runs: the same Terminal, nothing started.
    let (status, body) = setup.reopen(id, "talk").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json_of(&body)["terminal_id"], reopened.as_str());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(setup.hung_pids().len(), 2);
    assert_eq!(setup.terminal_count().await, 1);
}

#[tokio::test]
async fn takeover_of_a_failed_autonomous_opencode_step_resumes_its_session_by_hand_and_step_done_ends_it()
 {
    let setup = Setup::faked().await;
    // `permissions: all` gives the autonomous run `--auto`: the Takeover
    // must not (`mini` has none).
    let id = setup
        .run(&[
            step_with(
                "draft",
                "opencode",
                "FAKE_EXIT_LATE Write.",
                "permissions: all",
            ),
            step_with("last", "omp", "Finish.", "needs: [draft]"),
        ])
        .await;
    let failed = setup.finished(id).await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    let draft = row(&failed, "draft");
    assert_eq!(draft["failure"], "exit code 3");
    assert_eq!(draft["can_take_over"], true);
    let session = session_id(&failed, "draft");
    setup.session_archived("opencode", &session).await;

    let (status, body) = setup.takeover(id, "draft").await;

    assert_eq!(status, StatusCode::CREATED, "{body}");
    let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    let detail = setup.running_in(id, "draft", &terminal).await;
    assert_eq!(detail["status"], "waiting", "{detail:#}");
    let draft = row(&detail, "draft");
    assert_eq!(draft["waiting_for"], "user");
    assert_eq!(draft["failure"], "exit code 3");
    assert!(draft["taken_over_at"].is_string());
    assert_eq!(session_id(&detail, "draft"), session);
    // The same session, never a fork, with no prompt and no `--auto`.
    setup.type_line(&terminal, "args");
    let replies = setup.replies("opencode", &session, 2).await;
    assert_eq!(
        replies.last().unwrap(),
        &format!("args: mini --standalone --session {session} --model p/m-draft#low")
    );
    let (status, _) = setup.takeover(id, "draft").await;
    assert_eq!(status, StatusCode::CONFLICT);

    // The user finishes by hand: Step done ends the step and starts `last`.
    setup.type_line(&terminal, "reply_marked the finished draft");
    setup.session_file_holds("the finished draft").await;
    let (status, body) = setup.done(id, "draft").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(row(&detail, "draft")["deliverable"], "the finished draft");
    assert!(deliverable(&detail, "last").contains("### draft\n\nthe finished draft"));
}

// --- OpenCode steps repeated over items, parallel ones included (ticket
// #278, spec #270): nothing Source-specific, the seams of the other Sources
// on the fake `opencode`.

impl Setup {
    /// `tickets` (replying with `block`), then `implement`, once per item
    /// (`parallel` or one at a time, `repeated_extra` lines after its
    /// prompt), then `review`: every step on OpenCode.
    async fn run_opencode_items(&self, block: &str, parallel: bool, repeated_extra: &str) -> i64 {
        let marker = self.reply_marker("items", block);
        let parallel = if parallel { "parallel: true\n" } else { "" };
        self.run(&[
            step_with("tickets", "opencode", &format!("do tickets {marker}"), ""),
            step_with(
                "implement",
                "opencode",
                "do implement",
                &format!("for_each: tickets\n{parallel}{repeated_extra}"),
            ),
            step_with("review", "opencode", "do review", "needs: [implement]"),
        ])
        .await
    }

    /// The archived OpenCode session `session`, once it is there.
    async fn opencode_session(&self, session: &str) -> Value {
        self.session_archived("opencode", session).await;
        self.get(&format!("/api/sessions/opencode/{session}"))
            .await
            .1
    }

    /// The archived OpenCode session `session`, once its archived copy
    /// holds `text`: a session archived before its last run reaches the
    /// Archive only at the watcher's next pass.
    async fn opencode_session_holding(&self, session: &str, text: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let archived = self.opencode_session(session).await.to_string();
            if archived.contains(text) {
                return archived;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {text:?} in opencode/{session}: {archived}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test]
async fn a_repeated_opencode_step_runs_a_session_per_item_and_a_failed_item_leaves_its_dependants_pending_until_its_retry()
 {
    let setup = Setup::faked().await;
    let (marker, release) = setup.fail_until("t2");
    // Run order: t1, t2, t3, t4. t3 needs t2, which fails; t4 is independent
    // and last, with no marker (review would echo it).
    let block = items_block(&[
        ("t1", &[], "do t1"),
        ("t2", &[], &format!("do t2 FAKE_ERROR_LINE=boom {marker}")),
        ("t3", &["t2"], "do t3"),
        ("t4", &[], "do t4"),
    ]);
    let id = setup.run_opencode_items(&block, false, "").await;

    let failed = setup.finished(id).await;

    assert_eq!(failed["status"], "failed", "{failed:#}");
    assert_eq!(
        item_statuses(&failed, "implement"),
        ["done", "failed", "pending", "done"]
    );
    let t2 = item_row(&failed, "implement", "t2");
    assert_eq!(t2["failure"], "opencode: fake error: boom");
    assert_eq!(t2["can_retry"], true);
    assert_eq!(row(&failed, "review")["status"], "pending");
    // One OpenCode session per item that started, each run on the id
    // encordia chose for it, the model with the effort as its variant, and
    // the session carrying its Workflow badge.
    let mut sessions = Vec::new();
    for item in ["t1", "t2", "t4"] {
        let session = item_session_id(&failed, "implement", item);
        assert_eq!(
            item_row(&failed, "implement", item)["session"]["source"],
            "opencode"
        );
        assert!(
            session.starts_with("ses_") && session.len() == 30,
            "{session}"
        );
        let archived = setup.opencode_session(&session).await;
        assert_eq!(
            archived["workflow"]["step_id"], "implement",
            "{item}: {archived:#}"
        );
        assert_eq!(archived["workflow"]["item_id"], item, "{archived:#}");
        sessions.push(session);
    }
    sessions.sort();
    sessions.dedup();
    assert_eq!(sessions.len(), 3, "a session per item");
    for item in ["t1", "t4"] {
        let session = item_session_id(&failed, "implement", item);
        let text = item_row(&failed, "implement", item)["deliverable"]
            .as_str()
            .unwrap();
        assert!(
            text.starts_with(&format!(
                "args: run --standalone --session {session} --format json --model p/m-implement#low\ncwd:{}\n",
                setup.repo.display()
            )),
            "{item}: {text}"
        );
        assert!(text.contains(&format!("## Item {item}")), "{text}");
    }
    let dependant = item_row(&failed, "implement", "t3");
    assert_eq!(dependant["session"], Value::Null);
    assert_eq!(dependant["started_at"], Value::Null);
    let done_before = item_row(&failed, "implement", "t1").clone();
    let first = item_session_id(&failed, "implement", "t2");
    std::fs::write(&release, "").unwrap();

    let (status, body) = setup.retry_item(id, "implement", "t2").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "done", "done", "done"]
    );
    assert_eq!(item_row(&detail, "implement", "t1"), &done_before);
    let retried = item_row(&detail, "implement", "t2");
    let second = item_session_id(&detail, "implement", "t2");
    assert_ne!(second, first);
    assert_eq!(retried["session"]["source"], "opencode");
    assert_eq!(
        earlier_of(retried),
        [(
            first,
            "retry".to_string(),
            Some("opencode: fake error: boom".to_string())
        )]
    );
    // The step's deliverable is each item's, in run order, under its id.
    let review = deliverable(&detail, "review");
    let headings: Vec<usize> = ["t1", "t2", "t3", "t4"]
        .iter()
        .map(|item| {
            review
                .find(&format!("#### {item}\n"))
                .unwrap_or_else(|| panic!("no heading for {item}: {review}"))
        })
        .collect();
    assert!(
        headings.windows(2).all(|pair| pair[0] < pair[1]),
        "{review}"
    );
}

#[tokio::test]
async fn two_parallel_opencode_items_run_at_once_each_session_recorded_in_its_worktree_with_its_own_diff_merged_as_for_the_other_sources()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("go");
    let wait = hold(&release);
    // t3 comes last with no marker (review would echo it) and needs both:
    // its base holds what t1 and t2 committed.
    let block = items_block(&[
        ("t1", &[], &format!("do t1 {wait} FAKE_COMMIT=a.txt:one")),
        ("t2", &[], &format!("do t2 {wait} FAKE_COMMIT=b.txt:two")),
        ("t3", &["t1", "t2"], "do t3 FAKE_LIST_FILES"),
    ]);
    let id = setup.run_opencode_items(&block, true, "").await;

    let running = setup
        .wait_for(id, "t1 and t2 to run", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "running"
                && maybe_item(detail, "implement", "t2")["status"] == "running"
        })
        .await;
    let worktree = |item: &str| setup.worktrees.join(id.to_string()).join(item);
    for item in ["t1", "t2"] {
        let row = item_row(&running, "implement", item);
        assert_eq!(row["worktree"], worktree(item).to_str().unwrap(), "{row:#}");
        assert_eq!(row["branch"], format!("encordia/{id}/{item}"), "{row:#}");
    }
    assert_eq!(
        item_row(&running, "implement", "t3")["status"],
        "pending",
        "{running:#}"
    );
    // Live: each item's diff is its own worktree's.
    std::fs::write(worktree("t1").join("typing.txt"), "now\n").unwrap();
    let live = setup.item_diff_of(id, "implement", "t1").await;
    assert_eq!(live["state"], "live", "{live:#}");
    assert_eq!(diff_paths(&live), ["typing.txt"], "{live:#}");
    assert_eq!(
        diff_paths(&setup.item_diff_of(id, "implement", "t2").await),
        Vec::<String>::new()
    );
    std::fs::remove_file(worktree("t1").join("typing.txt")).unwrap();

    std::fs::write(&release, "").unwrap();
    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "done", "done"]
    );
    // Each session ran in its worktree (the process's `PWD`) and was
    // recorded there, not in the Workflow's directory.
    let mut starts = setup.pwd_of_starts("opencode");
    starts.retain(|pwd| pwd.starts_with(setup.worktrees.to_str().unwrap()));
    assert_eq!(
        starts,
        [
            worktree("t1").to_str().unwrap(),
            worktree("t2").to_str().unwrap(),
            worktree("t3").to_str().unwrap(),
        ]
    );
    for item in ["t1", "t2", "t3"] {
        let session = item_session_id(&detail, "implement", item);
        let archived = setup.opencode_session(&session).await;
        assert_eq!(
            archived["session"]["cwd"],
            worktree(item).to_str().unwrap(),
            "{item}: {archived:#}"
        );
        let text = item_row(&detail, "implement", item)["deliverable"]
            .as_str()
            .unwrap();
        assert!(
            text.contains(&format!("\ncwd:{}\n", worktree(item).display())),
            "{text}"
        );
        assert!(text.contains(&format!("`encordia/{id}/{item}`")), "{text}");
    }
    // Merged as for the other Sources: a merge commit for each item with
    // commits, `nothing` for the one with none, then worktrees and branches
    // removed.
    for item in ["t1", "t2"] {
        let row = item_row(&detail, "implement", item);
        assert_eq!(row["merge"]["state"], "merged", "{item}: {row:#}");
    }
    assert_eq!(
        item_row(&detail, "implement", "t3")["merge"]["state"],
        "nothing"
    );
    eventually("the worktrees to go", || setup.worktree_paths().len() == 1).await;
    assert!(setup.encordia_branches().is_empty());
    assert!(setup.repo.join("a.txt").exists() && setup.repo.join("b.txt").exists());
    let t3 = item_row(&detail, "implement", "t3")["deliverable"]
        .as_str()
        .unwrap();
    assert!(t3.contains("a.txt") && t3.contains("b.txt"), "{t3}");
    // Each item's diff is its own commit, readable after the merge.
    for (item, file) in [("t1", "a.txt"), ("t2", "b.txt")] {
        let diff = setup.item_diff_of(id, "implement", item).await;
        assert_eq!(diff["state"], "frozen", "{item}: {diff:#}");
        assert_eq!(diff_paths(&diff), [file], "{item}: {diff:#}");
    }
}

#[tokio::test]
async fn the_figures_of_a_workflow_with_opencode_steps_include_them_cost_unsplit_time_and_status_history()
 {
    let setup = Setup::faked().await;
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COST=0.25"),
        ("t2", &[], "do t2 FAKE_COST=0.5"),
    ]);
    let marker = setup.reply_marker("items", &block);
    let id = setup
        .run(&[
            step_with(
                "tickets",
                "opencode",
                &format!("do tickets {marker} FAKE_COST=0.125"),
                "gate: true",
            ),
            step_with("implement", "opencode", "do implement", "for_each: tickets"),
        ])
        .await;
    setup.waiting(id, "tickets").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (status, body) = setup.approve(id, "tickets").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    assert_eq!(setup.finished(id).await["status"], "done");
    // The figures are in the raw row, which `Setup::detail` strips.
    let (_, detail) = setup.get(&format!("/api/workflows/{id}")).await;

    // The recorded cost OpenCode gives has no split: it is "Unsplit".
    let t1 = &item_row(&detail, "implement", "t1")["stats"];
    assert_eq!(t1["cost"]["kind"], "recorded", "{t1:#}");
    assert_eq!(t1["cost"]["usd"], 0.25, "{t1:#}");
    assert_eq!(t1["cost_by_kind"]["unsplit"], 0.25, "{t1:#}");
    assert_eq!(t1["cost_by_kind"]["input"], 0.0, "{t1:#}");
    assert_eq!(t1["by_model"][0]["model"], "fake-model", "{t1:#}");
    assert_eq!(t1["by_model"][0]["provider"], "fake", "{t1:#}");
    assert_eq!(t1["cache_hit_rate"], 0.0, "{t1:#}");
    assert_eq!(t1["rework_cost"]["usd"], 0.0, "{t1:#}");
    assert_eq!(t1["failures"], 0);
    // The repeated step and the Workflow add them up.
    let implement = &row(&detail, "implement")["stats"];
    assert_eq!(implement["cost"]["usd"], 0.75, "{implement:#}");
    assert_eq!(implement["cost_by_kind"]["unsplit"], 0.75, "{implement:#}");
    let stats = &detail["stats"];
    assert_eq!(stats["cost"]["kind"], "recorded", "{stats:#}");
    assert_eq!(stats["cost"]["usd"], 0.875, "{stats:#}");
    assert_eq!(stats["rework_cost"]["usd"], 0.0, "{stats:#}");
    // The causes of the Waiting time add up to what no activity covers (to
    // the millisecond each is cut to), and the gate of the first step is
    // among them.
    let waiting = &stats["waiting"];
    let causes: i64 = ["gate", "user", "queue", "stopped", "other", "not_recorded"]
        .iter()
        .map(|cause| waiting[format!("{cause}_ms")].as_i64().unwrap())
        .sum();
    let uncovered = stats["elapsed_ms"].as_i64().unwrap() - stats["active_ms"].as_i64().unwrap();
    assert!((uncovered - causes).abs() <= 6, "{stats:#}");
    assert!(waiting["gate_ms"].as_i64().unwrap() >= 150, "{stats:#}");
    // The session's own Active time is the one of its LLM call: the fake's
    // session dates are fixed, so the Workflow's window never covers them.
    let session = item_session_id(&detail, "implement", "t1");
    let archived = setup.opencode_session(&session).await;
    let agent = archived["session"]["agents"][0]["id"].as_str().unwrap();
    assert_eq!(
        archived["agent_stats"][agent]["active_ms"], 3000,
        "{archived:#}"
    );
    // The Status history of OpenCode steps and items is the engine's, as
    // for any Source.
    assert_eq!(setup.states(id, "tickets"), ["running", "gate"]);
    assert_eq!(setup.states(id, "implement/t1"), ["running"]);
    assert_eq!(setup.states(id, "implement/t2"), ["running"]);
}

// --- A Workflow in its own Workflow worktree (milestone 6j, ADR 0032, spec
// #328, ticket #332): `new_worktree: {from}` instead of `cwd`.

impl Setup {
    /// A real repository whose `main` is pushed to a bare `origin`
    /// (`origin/main`, the Default branch), the root then moved to a branch
    /// `work` with a commit `origin/main` lacks. Returns `origin/main`'s
    /// commit.
    fn git_init_with_origin(&self) -> String {
        self.git_init();
        // The templates and skills the test writes are not Uncommitted files.
        std::fs::write(
            self.repo.join(".git/info/exclude"),
            ".encordia/\n.agents/\n",
        )
        .unwrap();
        self.git(&["branch", "-M", "main"]);
        let origin = self.repo.parent().unwrap().join("origin.git");
        let created = std::process::Command::new("git")
            .args(["init", "--bare", "--quiet"])
            .arg(&origin)
            .output()
            .unwrap();
        assert!(created.status.success());
        self.git(&["remote", "add", "origin", origin.to_str().unwrap()]);
        self.git(&["push", "--quiet", "-u", "origin", "main"]);
        let main = self.git(&["rev-parse", "main"]).trim().to_string();
        self.git(&["switch", "--quiet", "-c", "work"]);
        std::fs::write(self.repo.join("work.txt"), "work\n").unwrap();
        self.git(&["add", "work.txt"]);
        self.git(&["commit", "--quiet", "-m", "work"]);
        main
    }

    /// A local branch `name`, pushed to `origin` as its upstream, at the
    /// commit of `origin/main`; the root stays where it is.
    fn push_branch(&self, name: &str) {
        self.git(&["branch", name, "origin/main"]);
        self.git(&["push", "--quiet", "-u", "origin", name]);
    }

    /// `POST /api/projects/{project}/workflows` of `flow` with exactly
    /// `body`'s members besides the template.
    async fn launch_flow_in(&self, project: &str, body: Value) -> (StatusCode, String) {
        let mut full = json!({ "template": "flow" });
        for (key, value) in body.as_object().unwrap() {
            full[key] = value.clone();
        }
        self.send(
            "POST",
            &format!("/api/projects/{project}/workflows"),
            Some(full),
        )
        .await
    }

    /// Launches `flow` in a new Workflow worktree started from `from`.
    async fn launch_from(&self, from: &str) -> (StatusCode, String) {
        self.launch_flow_in(
            &self.project_id.to_string(),
            json!({ "new_worktree": { "from": from } }),
        )
        .await
    }

    /// What a launch must leave alone in the repository: the checked-out
    /// branch, `HEAD`, the status and the local branches.
    fn root_state(&self) -> (String, String, String, String) {
        (
            self.git(&["branch", "--show-current"]),
            self.git(&["rev-parse", "HEAD"]),
            self.git(&["status", "--porcelain"]),
            self.git(&["branch", "--format=%(refname:short)"]),
        )
    }

    /// No Workflow, no Workflow worktree directory (the project's own
    /// included) and no worktree registered with git but the root.
    async fn assert_no_workflow_worktree_made(&self) {
        assert_eq!(self.workflows().await, json!([]));
        let left: Vec<_> = std::fs::read_dir(&self.workflow_worktrees)
            .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
            .unwrap_or_default();
        assert_eq!(left, Vec::<PathBuf>::new());
        assert_eq!(self.worktree_paths(), [self.repo.to_str().unwrap()]);
    }
}

#[tokio::test]
async fn a_workflow_launched_in_a_new_workflow_worktree_runs_there_detached_at_the_start_point() {
    let setup = Setup::faked().await;
    let main = setup.git_init_with_origin();
    setup.write_template("flow", &template_of(&[step("only", "")]));
    let before = setup.root_state();

    let (status, text) = setup.launch_from("origin/main").await;

    assert_eq!(status, StatusCode::CREATED, "{text}");
    let answer = json_of(&text);
    let id = answer["id"].as_i64().unwrap();
    let dir = PathBuf::from(answer["cwd"].as_str().unwrap());
    // Under the root of Workflow worktrees, in a directory of the project.
    assert_eq!(
        dir.parent().unwrap(),
        setup.workflow_worktrees.join(setup.project_id.to_string())
    );
    assert!(dir.is_dir());
    // Detached at the commit of the start point, which the root is not at.
    assert_eq!(setup.git_in(&dir, &["rev-parse", "HEAD"]).trim(), main);
    assert_ne!(setup.git(&["rev-parse", "HEAD"]).trim(), main);
    assert_eq!(setup.git_in(&dir, &["branch", "--show-current"]), "");
    // The Workflow records where it runs and where it started, and its
    // steps ran there.
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(detail["cwd"], dir.to_str().unwrap());
    assert_eq!(
        detail["start"],
        json!({ "ref": "origin/main", "commit": main })
    );
    assert!(
        deliverable(&detail, "only").contains(&format!("\ncwd:{}\n", dir.display())),
        "{detail:#}"
    );
    // The root keeps its branch, `HEAD`, files and branches: encordia made
    // no branch.
    assert_eq!(setup.root_state(), before);
}

#[tokio::test]
async fn a_workflow_worktree_is_listed_with_the_projects_worktrees_and_accepted_as_a_cwd() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template("flow", &template_of(&[step("only", "")]));
    let (_, text) = setup.launch_from("origin/main").await;
    let dir = json_of(&text)["cwd"].as_str().unwrap().to_string();

    let (status, project) = setup
        .get(&format!("/api/projects/{}", setup.project_id))
        .await;

    assert_eq!(status, StatusCode::OK);
    let listed: Vec<&str> = project["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .map(|worktree| worktree["path"].as_str().unwrap())
        .collect();
    assert_eq!(listed, [dir.as_str()], "{project:#}");
    let (status, text) = setup.launch(json!({ "cwd": dir })).await;
    assert_eq!(status, StatusCode::CREATED, "{text}");
    assert_eq!(json_of(&text)["cwd"], dir.as_str());
    assert_eq!(
        setup.finished(json_of(&text)["id"].as_i64().unwrap()).await["start"],
        Value::Null
    );
}

#[tokio::test]
async fn a_launch_with_a_cwd_answers_the_id_and_the_cwd() {
    let setup = Setup::faked().await;
    setup.write_template("flow", &template_of(&[step("only", "")]));

    let (status, text) = setup.launch(json!({})).await;

    assert_eq!(status, StatusCode::CREATED, "{text}");
    let answer = json_of(&text);
    assert!(answer["id"].as_i64().is_some(), "{text}");
    assert_eq!(answer["cwd"], setup.repo.to_str().unwrap());
}

#[tokio::test]
async fn a_launch_with_both_a_cwd_and_a_new_worktree_is_422_and_with_neither_is_400_without_a_start_ref()
 {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template("flow", &template_of(&[step("only", "")]));
    let project = setup.project_id.to_string();

    let (both, both_text) = setup
        .launch_flow_in(
            &project,
            json!({ "cwd": setup.repo.to_str().unwrap(), "new_worktree": { "from": "origin/main" } }),
        )
        .await;
    let (neither, neither_text) = setup.launch_flow_in(&project, json!({})).await;

    assert_eq!(both, StatusCode::UNPROCESSABLE_ENTITY, "{both_text}");
    assert_eq!(neither, StatusCode::BAD_REQUEST, "{neither_text}");
    setup.assert_no_workflow_worktree_made().await;
}

#[tokio::test]
async fn a_new_workflow_worktree_is_refused_with_422_without_git_without_a_repository_and_on_a_bare_root()
 {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template("flow", &template_of(&[step("only", "")]));
    let (plain, _) = setup.declare_plain_project(&[step("only", "")]);
    let bare_root = setup.repo.parent().unwrap().join("bare");
    let created = std::process::Command::new("git")
        .args(["init", "--bare", "--quiet"])
        .arg(&bare_root)
        .output()
        .unwrap();
    assert!(created.status.success());
    std::fs::create_dir_all(bare_root.join(".encordia/workflows")).unwrap();
    std::fs::write(
        bare_root.join(".encordia/workflows/flow.yaml"),
        template_of(&[step("only", "")]),
    )
    .unwrap();
    let bare = archive::declare_project(&mut archive::open(&setup.db_path).unwrap(), &bare_root)
        .unwrap()
        .id;
    let body = json!({ "new_worktree": { "from": "origin/main" } });

    let (status, text) = setup.launch_flow_in(&plain.to_string(), body.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert!(text.contains("no git repository"), "{text}");

    let (status, text) = setup.launch_flow_in(&bare.to_string(), body.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert!(text.contains("not a git working tree"), "{text}");

    setup.take_git_off_the_path();
    let (status, text) = setup
        .launch_flow_in(&setup.project_id.to_string(), body)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert!(text.contains("`git` was not found"), "{text}");

    setup.assert_no_workflow_worktree_made().await;
}

#[tokio::test]
async fn a_start_point_the_list_does_not_have_is_400_and_creates_nothing() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template("flow", &template_of(&[step("only", "")]));

    // A name the list lacks is refused, even one git could resolve.
    for from in ["origin/nowhere", "HEAD", "refs/heads/work"] {
        let (status, text) = setup.launch_from(from).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{from}: {text}");
    }

    setup.assert_no_workflow_worktree_made().await;
}

#[tokio::test]
async fn a_start_point_that_is_no_longer_clean_when_the_launch_reads_it_is_409_with_its_reason() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template("flow", &template_of(&[step("only", "")]));
    setup.push_branch("feat");
    setup.push_branch("topic");
    // `feat` is checked out in the root, `topic` nowhere.
    setup.git(&["switch", "--quiet", "feat"]);
    let (_, listed) = setup
        .get(&format!("/api/projects/{}/start-points", setup.project_id))
        .await;
    for point in listed.as_array().unwrap() {
        if point["ref"] == "feat" || point["ref"] == "topic" {
            assert_eq!(point["clean"], true, "{listed:#}");
        }
    }

    // `feat` gets an Uncommitted file after the page's last read.
    std::fs::write(setup.repo.join("scratch.txt"), "half done\n").unwrap();
    let (status, text) = setup.launch_from("feat").await;
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(
        text.contains(&format!("uncommitted files in {}", setup.repo.display())),
        "{text}"
    );

    // `topic` moves ahead of its upstream.
    std::fs::remove_file(setup.repo.join("scratch.txt")).unwrap();
    setup.git(&["switch", "--quiet", "topic"]);
    std::fs::write(setup.repo.join("topic.txt"), "topic\n").unwrap();
    setup.git(&["add", "topic.txt"]);
    setup.git(&["commit", "--quiet", "-m", "topic"]);
    setup.git(&["switch", "--quiet", "work"]);
    let (status, text) = setup.launch_from("topic").await;
    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(text.contains("1 ahead of origin/topic"), "{text}");

    setup.assert_no_workflow_worktree_made().await;
}

#[tokio::test]
async fn a_launch_that_fails_to_record_the_workflow_removes_the_workflow_worktree_it_made() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template("flow", &template_of(&[step("only", "")]));
    // `CreateWorkflow` cannot write the steps.
    rusqlite::Connection::open(&setup.db_path)
        .unwrap()
        .execute_batch("DROP TABLE workflow_steps")
        .unwrap();

    let (status, text) = setup.launch_from("origin/main").await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{text}");
    let left: Vec<_> = std::fs::read_dir(&setup.workflow_worktrees)
        .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
        .unwrap_or_default();
    assert_eq!(left, Vec::<PathBuf>::new());
    assert_eq!(setup.worktree_paths(), [setup.repo.to_str().unwrap()]);
    assert_eq!(
        std::fs::read_dir(setup.repo.join(".git/worktrees"))
            .map(|entries| entries.count())
            .unwrap_or(0),
        0
    );
}

// --- A Workflow in a Workflow worktree for the rest of its life (milestone
// 6j, ADR 0032, spec #328, ticket #333): the root is never touched.

impl Setup {
    /// Launches `flow` in a new Workflow worktree started from `from`:
    /// its id and its directory.
    async fn launch_from_ok(&self, from: &str) -> (i64, PathBuf) {
        let (status, text) = self.launch_from(from).await;
        assert_eq!(status, StatusCode::CREATED, "{text}");
        let answer = json_of(&text);
        (
            answer["id"].as_i64().unwrap(),
            PathBuf::from(answer["cwd"].as_str().unwrap()),
        )
    }

    /// The subjects of the merge commits `dir`'s `HEAD` follows, oldest first.
    fn merge_subjects_in(&self, dir: &Path) -> Vec<String> {
        self.git_in(
            dir,
            &[
                "log",
                "--merges",
                "--first-parent",
                "--format=%s",
                "--reverse",
            ],
        )
        .lines()
        .map(str::to_string)
        .collect()
    }
}

#[tokio::test]
async fn the_items_of_a_parallel_step_in_a_workflow_worktree_start_from_its_head_and_are_merged_into_it()
 {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    let release = setup.release_path("go");
    let wait = format!("FAKE_WAIT_UNTIL={}", release.display());
    // The first step commits `base.txt` in the Workflow worktree: the items
    // start from a `HEAD` that neither the root nor `origin/main` has.
    let block = items_block(&[
        ("t1", &[], &format!("do t1 {wait} FAKE_COMMIT=a.txt:one")),
        ("t2", &[], &format!("do t2 {wait} FAKE_COMMIT=b.txt:two")),
        (
            "t3",
            &["t1", "t2"],
            "do t3 FAKE_COMMIT=c.txt:three FAKE_LIST_FILES",
        ),
        // The step after the repeated one takes the markers of the last item
        // echoed in its deliverable for its own: this one has none.
        ("t4", &["t3"], "do t4"),
    ]);
    setup.write_parallel_items_template(&block, "", "FAKE_COMMIT=base.txt:base");
    let before = setup.root_state();
    let (id, dir) = setup.launch_from_ok("origin/main").await;

    let running = setup
        .wait_for(id, "t1 and t2 to run", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "running"
                && maybe_item(detail, "implement", "t2")["status"] == "running"
        })
        .await;

    // Each item has its own worktree, under the Item worktree root, not in
    // the Workflow worktree, on its own branch, and started from the
    // Workflow worktree's `HEAD`.
    let item_dir = |item: &str| setup.worktrees.join(id.to_string()).join(item);
    let workflow_head = setup
        .git_in(&dir, &["rev-parse", "HEAD"])
        .trim()
        .to_string();
    for item in ["t1", "t2"] {
        let worktree = item_dir(item);
        assert!(!worktree.starts_with(&dir), "{}", worktree.display());
        assert_eq!(
            item_row(&running, "implement", item)["worktree"],
            worktree.to_str().unwrap()
        );
        assert_eq!(
            setup.branch_of_worktree(worktree.to_str().unwrap()),
            Some(format!("encordia/{id}/{item}"))
        );
        setup.git_in(
            &worktree,
            &["merge-base", "--is-ancestor", &workflow_head, "HEAD"],
        );
        assert!(worktree.join("base.txt").is_file());
    }
    // The items' branches are the only change in the repository meanwhile.
    let meanwhile = setup.root_state();
    assert_eq!(
        (&meanwhile.0, &meanwhile.1, &meanwhile.2),
        (&before.0, &before.1, &before.2)
    );

    std::fs::write(&release, "").unwrap();
    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(
        item_statuses(&detail, "implement"),
        ["done", "done", "done", "done"]
    );
    // The items were merged into the Workflow worktree, t3 after the two it
    // needed, whose files its base held.
    let merges = setup.merge_subjects_in(&dir);
    assert_eq!(merges.len(), 3, "{merges:?}");
    let mut first_two = merges[..2].to_vec();
    first_two.sort();
    assert!(first_two[0].starts_with("Merge item t1 of step implement"));
    assert!(first_two[1].starts_with("Merge item t2 of step implement"));
    assert!(merges[2].starts_with("Merge item t3 of step implement"));
    for file in ["base.txt", "a.txt", "b.txt", "c.txt"] {
        assert!(dir.join(file).is_file(), "{file}");
    }
    let t3 = item_row(&detail, "implement", "t3")["deliverable"]
        .as_str()
        .unwrap();
    let files = t3.rsplit("files: ").next().unwrap();
    for file in ["README", "base.txt", "a.txt", "b.txt"] {
        assert!(files.split_whitespace().any(|f| f == file), "{files}");
    }
    // Still detached: encordia made no branch for it, and the items'
    // worktrees and branches are gone.
    assert_eq!(setup.git_in(&dir, &["branch", "--show-current"]), "");
    assert_eq!(
        setup.worktree_paths(),
        [setup.repo.to_str().unwrap(), dir.to_str().unwrap()]
    );
    assert_eq!(setup.encordia_branches(), Vec::<String>::new());
    assert!(!setup.worktrees.join(id.to_string()).join("t1").exists());
    // The root's branch, `HEAD`, files and branches were never touched.
    assert_eq!(setup.root_state(), before);
    for file in ["base.txt", "a.txt", "b.txt", "c.txt"] {
        assert!(!setup.repo.join(file).exists(), "{file}");
    }
}

#[tokio::test]
async fn a_conflict_of_a_parallel_item_in_a_workflow_worktree_is_resolved_against_the_worktrees_head()
 {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    let block = setup.conflicting_block("FAKE_RESOLVE=README:merged");
    setup.write_parallel_items_template(&block, "", "");
    let before = setup.root_state();
    let (id, dir) = setup.launch_from_ok("origin/main").await;
    // `t1` and `t4` are merged into the Workflow worktree: that `HEAD` is
    // what `t2`'s resolution is told to merge.
    let head = setup.wait_for_conflicting_items_merged(id, &dir).await;
    assert_ne!(head, before.1.trim());
    setup.release_conflicting_item();

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(
        t2["conflict_resolution"],
        json!({"state": "resolved", "commit": head, "files": ["README"]}),
        "{t2:#}"
    );
    assert_eq!(t2["merge"]["state"], "merged", "{t2:#}");
    assert_eq!(
        std::fs::read_to_string(dir.join("README")).unwrap(),
        "merged\n"
    );
    let merges = setup.merge_subjects_in(&dir);
    assert_eq!(merges.len(), 2, "{merges:?}");
    assert!(merges[1].starts_with("Merge item t2 of step implement"));
    assert_eq!(
        std::fs::read_to_string(setup.repo.join("README")).unwrap(),
        "readme\n"
    );
    assert_eq!(setup.root_state(), before);
    assert_eq!(setup.encordia_branches(), Vec::<String>::new());
}

#[tokio::test]
async fn two_workflow_worktrees_of_one_project_run_side_by_side_in_two_directories() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    let (marker, release) = setup.wait_until("only");
    setup.write_template(
        "flow",
        &template_of(&[step_with(
            "only",
            "omp",
            &format!("{marker} FAKE_COMMIT=out.txt:done Work."),
            "",
        )]),
    );
    let before = setup.root_state();

    let (first, first_dir) = setup.launch_from_ok("origin/main").await;
    let (second, second_dir) = setup.launch_from_ok("origin/main").await;

    // Both are running, each in its own directory.
    setup.hanging(2).await;
    assert_ne!(first_dir, second_dir);
    let mut worktrees = setup.worktree_paths();
    worktrees.sort();
    let mut want = vec![
        setup.repo.to_str().unwrap().to_string(),
        first_dir.to_str().unwrap().to_string(),
        second_dir.to_str().unwrap().to_string(),
    ];
    want.sort();
    assert_eq!(worktrees, want);
    std::fs::write(&release, "").unwrap();
    for (id, dir, other) in [
        (first, &first_dir, &second_dir),
        (second, &second_dir, &first_dir),
    ] {
        let detail = setup.finished(id).await;
        assert_eq!(detail["status"], "done", "{detail:#}");
        assert_eq!(detail["cwd"], dir.to_str().unwrap());
        let text = deliverable(&detail, "only");
        assert!(
            text.contains(&format!("\ncwd:{}\n", dir.display())),
            "{text}"
        );
        assert!(!text.contains(other.to_str().unwrap()), "{text}");
        assert_eq!(
            std::fs::read_to_string(dir.join("out.txt")).unwrap(),
            "done\n"
        );
    }
    assert_eq!(setup.root_state(), before);
    assert!(!setup.repo.join("out.txt").exists());
}

#[tokio::test]
async fn retry_takeover_and_resume_answer_422_once_the_workflow_worktree_is_gone_and_recreate_nothing()
 {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    // A failed Workflow (Retry, Takeover) and a stopped one (Resume).
    setup.write_template(
        "flow",
        &template_of(&[step_with("only", "omp", "FAKE_EXIT_LATE do it", "")]),
    );
    let (failed_id, failed_dir) = setup.launch_from_ok("origin/main").await;
    setup.finished(failed_id).await;
    let (marker, release) = setup.wait_until("work");
    setup.write_template(
        "flow",
        &template_of(&[step_with("only", "omp", &format!("{marker} Work."), "")]),
    );
    let (stopped_id, stopped_dir) = setup.launch_from_ok("origin/main").await;
    setup.hanging(1).await;
    let (status, body) = setup.stop(stopped_id).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    std::fs::write(&release, "").unwrap();
    let before = (
        setup.detail(failed_id).await,
        setup.detail(stopped_id).await,
        setup.terminal_count().await,
    );
    for dir in [&failed_dir, &stopped_dir] {
        setup.git(&["worktree", "remove", "--force", dir.to_str().unwrap()]);
    }

    let refusals = [
        setup.retry(failed_id, "only").await,
        setup.takeover(failed_id, "only").await,
        setup.resume(stopped_id).await,
    ];

    for ((status, body), dir) in refusals
        .iter()
        .zip([&failed_dir, &failed_dir, &stopped_dir])
    {
        assert_eq!(*status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert!(
            body.contains(&format!("directory {} does not exist", dir.display())),
            "{body}"
        );
        assert!(!dir.exists(), "{}", dir.display());
    }
    assert_eq!(
        (
            setup.detail(failed_id).await,
            setup.detail(stopped_id).await,
            setup.terminal_count().await,
        ),
        before
    );
    assert_eq!(setup.worktree_paths(), [setup.repo.to_str().unwrap()]);
}

// --- The shared launch path (milestone 10, spec #387, ticket #388): the
// function the Run box's route and the trigger manager both call, driven
// without HTTP.

use crate::launch::{self, LaunchPlace, LaunchRefusal, LaunchRequest};

impl Setup {
    /// A request to launch `template` in `place`, with nothing else.
    fn launch_request(&self, template: &str, place: LaunchPlace) -> LaunchRequest {
        LaunchRequest {
            project_id: self.project_id,
            template: template.to_string(),
            name: None,
            place,
            inputs: Default::default(),
            workflow_inputs: Default::default(),
            includes: None,
            firing: None,
        }
    }

    fn at_root(&self) -> LaunchPlace {
        LaunchPlace::Cwd(self.repo.to_str().unwrap().to_string())
    }

    /// Refuses `request` through the route and through the function:
    /// asserts the route's `status` and that its body is the function's
    /// reason, and returns the reason for the caller to check its kind.
    async fn refused_alike(&self, request: LaunchRequest, status: StatusCode) -> LaunchRefusal {
        let mut body = json!({ "template": request.template });
        match &request.place {
            LaunchPlace::Cwd(cwd) => body["cwd"] = json!(cwd),
            LaunchPlace::NewWorktree(from) => body["new_worktree"] = json!({ "from": from }),
            LaunchPlace::StartRef => {}
        }
        if let Some(name) = &request.name {
            body["name"] = json!(name);
        }
        body["inputs"] = json!(request.inputs);
        body["workflow_inputs"] = json!(request.workflow_inputs);
        let (answered, text) = self
            .send(
                "POST",
                &format!("/api/projects/{}/workflows", request.project_id),
                Some(body),
            )
            .await;

        let refusal = match launch::launch_workflow(&self.state.launch_context(), request).await {
            Ok(launched) => panic!("launched {launched:?}, the route answered {answered}: {text}"),
            Err(refusal) => refusal,
        };

        assert_eq!(answered, status, "{refusal:?}: {text}");
        assert_eq!(text, refusal.to_string());
        refusal
    }
}

#[tokio::test]
async fn launching_without_http_records_the_workflow_in_the_project_root() {
    let setup = Setup::faked().await;
    setup.write_template("flow", &template_of(&[step("only", "")]));
    let mut request = setup.launch_request("flow", setup.at_root());
    request.name = Some("by hand".to_string());

    let launched = launch::launch_workflow(&setup.state.launch_context(), request)
        .await
        .unwrap();

    assert_eq!(launched.cwd, setup.repo.to_str().unwrap());
    let detail = setup.finished(launched.id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(detail["name"], "by hand");
    assert_eq!(detail["template_name"], "flow");
    assert_eq!(detail["cwd"], setup.repo.to_str().unwrap());
}

#[tokio::test]
async fn launching_without_http_in_a_new_workflow_worktree_records_it_with_its_start() {
    let setup = Setup::faked().await;
    let main = setup.git_init_with_origin();
    setup.write_template("flow", &template_of(&[step("only", "")]));
    let request = setup.launch_request("flow", LaunchPlace::NewWorktree("origin/main".into()));

    let launched = launch::launch_workflow(&setup.state.launch_context(), request)
        .await
        .unwrap();

    let dir = PathBuf::from(&launched.cwd);
    assert_eq!(
        dir.parent().unwrap(),
        setup.workflow_worktrees.join(setup.project_id.to_string())
    );
    assert_eq!(setup.git_in(&dir, &["rev-parse", "HEAD"]).trim(), main);
    let detail = setup.finished(launched.id).await;
    assert_eq!(detail["cwd"], launched.cwd.as_str());
    assert_eq!(
        detail["start"],
        json!({ "ref": "origin/main", "commit": main })
    );
}

#[tokio::test]
async fn the_function_gives_the_reasons_the_route_answers_for_the_request_itself() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);

    let mut too_long = setup.launch_request("flow", setup.at_root());
    too_long.name = Some("n".repeat(101));
    let refusal = setup.refused_alike(too_long, StatusCode::BAD_REQUEST).await;
    assert!(
        matches!(refusal, LaunchRefusal::InvalidName(_)),
        "{refusal:?}"
    );

    let outside = LaunchPlace::Cwd(setup.repo.parent().unwrap().to_str().unwrap().to_string());
    let refusal = setup
        .refused_alike(
            setup.launch_request("flow", outside),
            StatusCode::BAD_REQUEST,
        )
        .await;
    assert!(
        matches!(refusal, LaunchRefusal::DirectoryNotAllowed),
        "{refusal:?}"
    );

    let mut unknown_project = setup.launch_request("flow", setup.at_root());
    unknown_project.project_id += 100;
    let refusal = setup
        .refused_alike(unknown_project, StatusCode::NOT_FOUND)
        .await;
    assert!(
        matches!(refusal, LaunchRefusal::UnknownProject),
        "{refusal:?}"
    );

    let refusal = setup
        .refused_alike(
            setup.launch_request("missing", setup.at_root()),
            StatusCode::NOT_FOUND,
        )
        .await;
    assert!(
        matches!(refusal, LaunchRefusal::UnknownTemplate),
        "{refusal:?}"
    );

    let mut wrong_inputs = setup.launch_request("flow", setup.at_root());
    wrong_inputs
        .workflow_inputs
        .insert("ghost".to_string(), "boo".to_string());
    let refusal = setup
        .refused_alike(wrong_inputs, StatusCode::BAD_REQUEST)
        .await;
    assert!(
        matches!(&refusal, LaunchRefusal::InvalidInputs(message) if message.contains("ghost")),
        "{refusal:?}"
    );

    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn the_function_gives_the_reasons_the_route_answers_for_the_template_and_the_directory() {
    let setup = Setup::indexing(&[Source::Omp]).await;
    setup.write_template("broken", &template_of(&[step("a", "needs: [missing]")]));
    setup.write_template(
        "flow",
        &template_of(&[step_with("tickets", "claude-code", "Split.", "")]),
    );

    let refusal = setup
        .refused_alike(
            setup.launch_request("broken", setup.at_root()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    assert!(
        matches!(&refusal, LaunchRefusal::InvalidTemplate(message) if message.contains("broken")),
        "{refusal:?}"
    );

    let refusal = setup
        .refused_alike(
            setup.launch_request("flow", setup.at_root()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    assert!(
        matches!(&refusal, LaunchRefusal::UnindexedSources(message) if message.contains("claude-code")),
        "{refusal:?}"
    );

    std::fs::remove_dir_all(&setup.repo).unwrap();
    let refusal = setup
        .refused_alike(
            setup.launch_request("flow", setup.at_root()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    assert!(
        matches!(refusal, LaunchRefusal::DirectoryGone(_)),
        "{refusal:?}"
    );

    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn the_function_gives_the_reasons_the_route_answers_for_a_parallel_step_without_git() {
    let setup = Setup::faked().await;
    setup.git_init();
    setup.write_template("flow", &template_of(&parallel_template()));
    setup.take_git_off_the_path();

    let refusal = setup
        .refused_alike(
            setup.launch_request("flow", setup.at_root()),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;

    assert!(
        matches!(&refusal, LaunchRefusal::ParallelRefused(message) if message.contains("`git` was not found")),
        "{refusal:?}"
    );
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn the_function_gives_the_reasons_the_route_answers_for_a_workflow_worktree() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template("flow", &template_of(&[step("only", "")]));

    let refusal = setup
        .refused_alike(
            setup.launch_request("flow", LaunchPlace::NewWorktree("nope".into())),
            StatusCode::BAD_REQUEST,
        )
        .await;
    assert!(
        matches!(refusal, LaunchRefusal::UnknownStartPoint(_)),
        "{refusal:?}"
    );

    setup.push_branch("feat");
    setup.git(&["switch", "--quiet", "feat"]);
    std::fs::write(setup.repo.join("scratch.txt"), "half done\n").unwrap();
    let refusal = setup
        .refused_alike(
            setup.launch_request("flow", LaunchPlace::NewWorktree("feat".into())),
            StatusCode::CONFLICT,
        )
        .await;
    assert!(
        matches!(&refusal, LaunchRefusal::WorktreeConflict(message) if message.contains("uncommitted files")),
        "{refusal:?}"
    );

    setup.take_git_off_the_path();
    let refusal = setup
        .refused_alike(
            setup.launch_request("flow", LaunchPlace::NewWorktree("origin/main".into())),
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
    assert!(
        matches!(refusal, LaunchRefusal::WorktreeUnprocessable(_)),
        "{refusal:?}"
    );

    setup.assert_no_workflow_worktree_made().await;
}

// --- A template's Start ref (spec #636, ticket #640, ADR 0061): the Workflow
// worktree is made at `start_from`, fetched first when it names a remote branch.

fn start_from_template() -> String {
    let template = template_of(&[step("only", "")]);
    template.replacen(
        "version: 1\n",
        "version: 1\nstart_from: \"{{ref}}\"\ninputs:\n  - id: ref\n    question: Where to start?\n",
        1,
    )
}

impl Setup {
    fn start_ref_request(&self, reference: &str) -> LaunchRequest {
        let mut request = self.launch_request("flow", LaunchPlace::StartRef);
        request
            .workflow_inputs
            .insert("ref".to_string(), reference.to_string());
        request
    }

    /// `origin` holds a branch `feat` one commit ahead of `origin/main`
    /// that this repository has no remote-tracking ref for: only a fetch
    /// brings it. Returns that commit.
    fn remote_only_branch(&self) -> String {
        self.git(&["push", "--quiet", "origin", "work:feat"]);
        self.git(&["update-ref", "-d", "refs/remotes/origin/feat"]);
        self.git(&["rev-parse", "work"]).trim().to_string()
    }
}

#[tokio::test]
async fn a_start_ref_naming_a_remote_branch_is_fetched_and_the_worktree_starts_at_its_fresh_commit()
{
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    let fresh = setup.remote_only_branch();
    setup.write_template("flow", &start_from_template());

    let launched = launch::launch_workflow(
        &setup.state.launch_context(),
        setup.start_ref_request("origin/feat"),
    )
    .await
    .unwrap();

    let dir = PathBuf::from(&launched.cwd);
    assert_eq!(
        dir.parent().unwrap(),
        setup.workflow_worktrees.join(setup.project_id.to_string())
    );
    assert_eq!(setup.git_in(&dir, &["rev-parse", "HEAD"]).trim(), fresh);
    let detail = setup.finished(launched.id).await;
    assert_eq!(
        detail["start"],
        json!({ "ref": "origin/feat", "commit": fresh })
    );
}

#[tokio::test]
async fn a_start_ref_naming_a_tag_or_a_sha_is_resolved_without_any_fetch() {
    let setup = Setup::faked().await;
    let main = setup.git_init_with_origin();
    setup.git(&["tag", "v1", &main]);
    // A fetch of any kind would now fail.
    setup.git(&["remote", "set-url", "origin", "/nonexistent/origin.git"]);
    setup.write_template("flow", &start_from_template());

    for reference in ["v1", main.as_str()] {
        let launched = launch::launch_workflow(
            &setup.state.launch_context(),
            setup.start_ref_request(reference),
        )
        .await
        .unwrap();
        let detail = setup.finished(launched.id).await;
        assert_eq!(
            detail["start"],
            json!({ "ref": reference, "commit": main }),
            "{reference}"
        );
    }
}

#[tokio::test]
async fn the_route_launches_a_start_ref_template_with_no_place_and_refuses_one_given() {
    let setup = Setup::faked().await;
    let main = setup.git_init_with_origin();
    setup.write_template("flow", &start_from_template());
    let path = format!("/api/projects/{}/workflows", setup.project_id);

    let (status, text) = setup
        .send(
            "POST",
            &path,
            Some(json!({ "template": "flow", "workflow_inputs": { "ref": "origin/main" } })),
        )
        .await;

    assert_eq!(status, StatusCode::CREATED, "{text}");
    let launched = json_of(&text);
    let id = launched["id"].as_i64().unwrap();
    // The step finishes at once and the Worktree cleanup follows: wait for
    // both before taking the list the refusals must leave unchanged.
    setup.cleanup_of(id).await;
    let detail = setup.detail(id).await;
    assert_eq!(
        detail["start"],
        json!({ "ref": "origin/main", "commit": main })
    );

    let before = setup.workflows().await;
    let refusal = setup
        .refused_alike(
            {
                let mut request = setup.start_ref_request("origin/main");
                request.place = setup.at_root();
                request
            },
            StatusCode::BAD_REQUEST,
        )
        .await;
    assert!(
        matches!(refusal, LaunchRefusal::PlaceMismatch(_)),
        "{refusal:?}"
    );
    let (status, text) = setup
        .send(
            "POST",
            &path,
            Some(json!({
                "template": "flow",
                "new_worktree": { "from": "origin/main" },
                "workflow_inputs": { "ref": "origin/main" },
            })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert_eq!(setup.workflows().await, before);
}

#[tokio::test]
async fn a_start_ref_that_does_not_resolve_or_cannot_be_fetched_is_refused_with_nothing_written() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template("flow", &start_from_template());

    let refusal = setup
        .refused_alike(setup.start_ref_request("nope"), StatusCode::CONFLICT)
        .await;
    assert!(
        matches!(&refusal, LaunchRefusal::UnknownRef(message) if message == "unknown ref nope"),
        "{refusal:?}"
    );

    let refusal = setup
        .refused_alike(
            setup.start_ref_request("origin/ghost"),
            StatusCode::CONFLICT,
        )
        .await;
    assert!(
        matches!(&refusal, LaunchRefusal::FetchFailed(message)
            if message.starts_with("fetch origin ghost failed: ")),
        "{refusal:?}"
    );

    for reference in ["-x", "--upload-pack=x", "origin/--upload-pack=x"] {
        let refusal = setup
            .refused_alike(setup.start_ref_request(reference), StatusCode::BAD_REQUEST)
            .await;
        assert!(
            matches!(refusal, LaunchRefusal::UnknownStartPoint(_)),
            "{reference:?}: {refusal:?}"
        );
    }

    setup.assert_no_workflow_worktree_made().await;
}

// --- A Workflow-end trigger launches a Workflow (milestone 10, spec #387,
// ticket #394, ADR 0042): armed through the routes, it watches the Workflows
// of one template that end in the project.

/// Launches an `impl` Workflow for each `flow` Workflow that ends `done`,
/// with the deliverable of its `spec` step as the `spec-issue` input.
const SPEC_TO_IMPL: &str = "\
version: 1
description: Implement each spec as soon as it is written
when:
  workflow_end:
    template: flow
template: impl
name: \"impl — {{workflow-name}}\"
inputs:
  spec-issue: \"{{deliverable-spec}}\"
";

/// The watched template: one step, `spec`, whose Reply is the content of the
/// file `reply` (and which fails until `fail_until` exists, when given).
fn spec_template(reply: &Path, fail_until: Option<&Path>) -> String {
    let fail = fail_until.map_or(String::new(), |path| {
        format!(" FAKE_FAIL_UNTIL={}", path.display())
    });
    template_of(&[step_with(
        "spec",
        "omp",
        &format!("do spec FAKE_REPLY_FILE={}{fail}", reply.display()),
        "",
    )])
}

/// The launched template: one step that holds on `hold` and receives the
/// `spec-issue` input in its prompt, with a skill.
fn impl_template(hold: &Path) -> String {
    format!(
        "version: 1\ninputs:\n  - id: spec-issue\n    question: Which issue?\nsteps:\n{}",
        step_with(
            "build",
            "omp",
            &format!(
                "do build FAKE_WAIT_UNTIL={} {{{{spec-issue}}}}",
                hold.display()
            ),
            "skills: [tdd]"
        )
    )
}

impl Setup {
    fn write_trigger(&self, name: &str, text: &str) {
        let dir = self.repo.join(".encordia/triggers");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}.yaml")), text).unwrap();
    }

    async fn trigger(&self, name: &str) -> Value {
        let (status, body) = self
            .get(&format!(
                "/api/projects/{}/triggers/{name}",
                self.project_id
            ))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    /// Arms trigger `name` as it is now, in `place` (`{"cwd": …}` or
    /// `{"new_worktree": {"from": …}}`).
    async fn arm(&self, name: &str, place: Value) -> Value {
        let fingerprint = self.trigger(name).await["fingerprint"].clone();
        let mut body = place;
        body["fingerprint"] = fingerprint;
        let (status, text) = self
            .send(
                "POST",
                &format!("/api/projects/{}/triggers/{name}/arm", self.project_id),
                Some(body),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        json_of(&text)
    }

    /// Launches `flow` as `name` and waits until it ends.
    async fn run_flow(&self, name: &str) -> Value {
        let id = self.launch_ok(json!({ "name": name })).await;
        self.finished(id).await
    }

    /// The rows of the project's Workflows of `template`, oldest first, once
    /// there are `count` of them (15 seconds at most).
    async fn workflows_of(&self, template: &str, count: usize) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let mut rows: Vec<Value> = self
                .workflows()
                .await
                .as_array()
                .unwrap()
                .iter()
                .filter(|row| row["template_name"] == template)
                .cloned()
                .collect();
            rows.reverse();
            if rows.len() >= count {
                return rows;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {count} {template} workflows, found {rows:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn firings(&self, name: &str) -> Vec<crate::trigger_store::StoredFiring> {
        let conn = archive::open_read_only(&self.db_path).unwrap();
        crate::trigger_store::read_firings(&conn, self.project_id, name).unwrap()
    }

    fn consumed_keys(&self, name: &str) -> Vec<crate::trigger_store::ConsumedKey> {
        let conn = archive::open_read_only(&self.db_path).unwrap();
        crate::trigger_store::read_consumed_keys(&conn, self.project_id, name).unwrap()
    }

    /// A repository with the watched template `flow` (replying with the
    /// content of the returned file), the launched template `impl` (holding
    /// until the second returned file exists) and the trigger `spec-to-impl`
    /// armed in a new Workflow worktree from `origin/main`.
    async fn armed_spec_to_impl(&self) -> (PathBuf, PathBuf, String) {
        self.armed_spec_to_impl_from("origin/main").await
    }

    /// [`Self::armed_spec_to_impl`] in a new Workflow worktree from `from`
    /// (`origin/main` or a branch made with [`Self::push_branch`]).
    async fn armed_spec_to_impl_from(&self, from: &str) -> (PathBuf, PathBuf, String) {
        let main = self.git_init_with_origin();
        if from != "origin/main" {
            self.push_branch(from);
        }
        let reply = self.repo.parent().unwrap().join("reply");
        let hold = self.release_path("impl");
        std::fs::write(&reply, "issue-42").unwrap();
        self.write_template("flow", &spec_template(&reply, None));
        self.write_template("impl", &impl_template(&hold));
        self.write_trigger("spec-to-impl", SPEC_TO_IMPL);
        self.arm("spec-to-impl", json!({ "new_worktree": { "from": from } }))
            .await;
        (reply, hold, main)
    }
}

#[tokio::test]
async fn a_workflow_end_launches_a_workflow_in_a_new_worktree_with_its_trigger_link_firing_and_key()
{
    let setup = Setup::faked().await;
    let (_, hold, main) = setup.armed_spec_to_impl().await;

    let ended = setup.run_flow("first spec").await;

    assert_eq!(ended["status"], "done", "{ended:#}");
    let ended_id = ended["id"].as_i64().unwrap();
    let launched = setup.workflows_of("impl", 1).await;
    let id = launched[0]["id"].as_i64().unwrap();
    let detail = setup.detail(id).await;
    // The name and the input are the trigger's, markers filled: the ended
    // Workflow's name and the deliverable of its `spec` step.
    assert_eq!(detail["name"], "impl — first spec", "{detail:#}");
    assert_eq!(detail["inputs"][0]["id"], "spec-issue");
    assert_eq!(detail["inputs"][0]["text"], "issue-42");
    // It runs in a Workflow worktree of its own, from the armed ref.
    let dir = PathBuf::from(detail["cwd"].as_str().unwrap());
    assert_eq!(
        dir.parent().unwrap(),
        setup.workflow_worktrees.join(setup.project_id.to_string())
    );
    assert_eq!(
        detail["start"],
        json!({ "ref": "origin/main", "commit": main })
    );
    // It says which Firing launched it.
    let firings = setup.firings("spec-to-impl");
    assert_eq!(firings.len(), 1, "{firings:?}");
    let firing = &firings[0];
    assert_eq!(
        detail["trigger"],
        json!({
            "name": "spec-to-impl",
            "key": ended_id.to_string(),
            "subject": ended_id.to_string(),
            "firing_id": firing.id
        })
    );
    assert_eq!(
        setup.workflows().await.as_array().unwrap()[0]["trigger"],
        detail["trigger"]
    );
    // The Firing and the consumed key of the ended Workflow.
    assert_eq!(
        firing.outcome,
        crate::trigger_store::FiringOutcome::Launched
    );
    assert_eq!(firing.workflow_id, Some(id));
    assert_eq!(firing.occurrence.key, ended_id.to_string());
    assert_eq!(firing.occurrence.values["workflow-status"], "done");
    assert_eq!(firing.consumed_keys, [ended_id.to_string()]);
    let keys = setup.consumed_keys("spec-to-impl");
    assert_eq!(keys.len(), 1, "{keys:?}");
    assert_eq!(keys[0].key, ended_id.to_string());
    assert_eq!(keys[0].firing_id, Some(firing.id));
    // A Workflow from the Run box has no trigger.
    assert_eq!(setup.detail(ended_id).await["trigger"], Value::Null);
    // It counts like any other Workflow in the project's Stats.
    let (_, stats) = setup
        .get(&format!("/api/projects/{}/stats", setup.project_id))
        .await;
    let counted = stats["templates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|template| template["name"] == "impl")
        .unwrap_or_else(|| panic!("{stats:#}"));
    assert_eq!(counted["workflow_count"], 1);
    std::fs::write(&hold, "").unwrap();
    setup.finished(id).await;
}

#[tokio::test]
async fn two_ended_workflows_launch_two_workflows_in_parallel() {
    let setup = Setup::faked().await;
    let (reply, hold, _) = setup.armed_spec_to_impl().await;

    let first = setup.run_flow("first").await["id"].as_i64().unwrap();
    std::fs::write(&reply, "issue-43").unwrap();
    let second = setup.run_flow("second").await["id"].as_i64().unwrap();

    let launched = setup.workflows_of("impl", 2).await;
    let mut details = Vec::new();
    for row in &launched {
        details.push(setup.detail(row["id"].as_i64().unwrap()).await);
    }
    // Both run at once, each in its own Workflow worktree, for its own spec.
    for detail in &details {
        assert_eq!(detail["status"], "running", "{detail:#}");
    }
    assert_ne!(details[0]["cwd"], details[1]["cwd"]);
    assert_eq!(details[0]["inputs"][0]["text"], "issue-42");
    assert_eq!(details[1]["inputs"][0]["text"], "issue-43");
    assert_eq!(details[0]["trigger"]["key"], first.to_string());
    assert_eq!(details[1]["trigger"]["key"], second.to_string());
    assert_eq!(setup.firings("spec-to-impl").len(), 2);
    std::fs::write(&hold, "").unwrap();
    for detail in &details {
        setup.finished(detail["id"].as_i64().unwrap()).await;
    }
}

#[tokio::test]
async fn a_workflow_that_ended_before_the_arming_does_not_fire() {
    let setup = Setup::faked().await;
    let main = setup.git_init_with_origin();
    let reply = setup.repo.parent().unwrap().join("reply");
    let hold = setup.release_path("impl");
    std::fs::write(&reply, "issue-42").unwrap();
    setup.write_template("flow", &spec_template(&reply, None));
    setup.write_template("impl", &impl_template(&hold));
    let before = setup.run_flow("before").await["id"].as_i64().unwrap();
    setup.write_trigger("spec-to-impl", SPEC_TO_IMPL);
    setup
        .arm(
            "spec-to-impl",
            json!({ "new_worktree": { "from": "origin/main" } }),
        )
        .await;
    assert!(!main.is_empty());

    let after = setup.run_flow("after").await["id"].as_i64().unwrap();

    let launched = setup.workflows_of("impl", 1).await;
    let detail = setup.detail(launched[0]["id"].as_i64().unwrap()).await;
    assert_eq!(detail["trigger"]["key"], after.to_string(), "{detail:#}");
    assert_eq!(detail["name"], "impl — after");
    let keys: Vec<String> = setup
        .consumed_keys("spec-to-impl")
        .into_iter()
        .map(|key| key.key)
        .collect();
    assert_eq!(keys, [after.to_string()]);
    assert!(!keys.contains(&before.to_string()));
    assert_eq!(setup.workflows_of("impl", 1).await.len(), 1);
    std::fs::write(&hold, "").unwrap();
}

#[tokio::test]
async fn a_changed_trigger_file_template_or_skill_needs_review_and_nothing_fires_until_it_is_armed_again()
 {
    let setup = Setup::faked().await;
    let (_, hold, _) = setup.armed_spec_to_impl().await;
    let place = json!({ "new_worktree": { "from": "origin/main" } });
    for what in ["the trigger file", "the template", "a skill"] {
        match what {
            "the trigger file" => setup.write_trigger(
                "spec-to-impl",
                &format!("{SPEC_TO_IMPL}# a change of mind\n"),
            ),
            "the template" => setup.write_template(
                "impl",
                &format!("{}# a change of plan\n", impl_template(&hold)),
            ),
            _ => std::fs::write(
                setup.repo.join(".agents/skills/tdd/SKILL.md"),
                "# skill, edited\n",
            )
            .unwrap(),
        }
        assert_eq!(
            setup.trigger("spec-to-impl").await["state"],
            "needs_review",
            "{what}"
        );
        setup.run_flow(what).await;
        setup.arm("spec-to-impl", place.clone()).await;
        assert_eq!(
            setup.trigger("spec-to-impl").await["state"],
            "armed",
            "{what}"
        );
    }

    // Nothing fired for the Workflows that ended in the meantime; armed
    // again, the trigger fires for the next one.
    let after = setup.run_flow("armed again").await["id"].as_i64().unwrap();
    let launched = setup.workflows_of("impl", 1).await;
    assert_eq!(launched.len(), 1, "{launched:?}");
    let detail = setup.detail(launched[0]["id"].as_i64().unwrap()).await;
    assert_eq!(detail["trigger"]["key"], after.to_string(), "{detail:#}");
    assert_eq!(setup.firings("spec-to-impl").len(), 1);
    std::fs::write(&hold, "").unwrap();
}

#[tokio::test]
async fn a_workflow_that_fails_is_retried_and_ends_done_has_one_key() {
    let setup = Setup::faked().await;
    let main = setup.git_init_with_origin();
    assert!(!main.is_empty());
    let reply = setup.repo.parent().unwrap().join("reply");
    let hold = setup.release_path("impl");
    let (_, fixed_path) = setup.fail_until("spec");
    std::fs::write(&reply, "issue-42").unwrap();
    setup.write_template("flow", &spec_template(&reply, Some(&fixed_path)));
    setup.write_template("impl", &impl_template(&hold));
    // A failed Workflow has no deliverable to hand on, and a blank input is
    // refused: the input is the status of the ended Workflow.
    setup.write_trigger(
        "spec-to-impl",
        &SPEC_TO_IMPL
            .replace(
                "    template: flow\n",
                "    template: flow\n    status: [failed, done]\n",
            )
            .replace("{{deliverable-spec}}", "{{workflow-status}}"),
    );
    setup
        .arm(
            "spec-to-impl",
            json!({ "new_worktree": { "from": "origin/main" } }),
        )
        .await;

    let failed = setup.run_flow("flaky").await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    let failed_id = failed["id"].as_i64().unwrap();
    setup.workflows_of("impl", 1).await;
    std::fs::write(&fixed_path, "").unwrap();
    let (status, body) = setup.retry(failed_id, "spec").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let done = setup.finished(failed_id).await;
    assert_eq!(done["status"], "done", "{done:#}");
    // The Workflow that ended `done` after its failure fires nothing more:
    // the next Workflow to end is the second one fired.
    let next = setup.run_flow("steady").await["id"].as_i64().unwrap();

    let launched = setup.workflows_of("impl", 2).await;
    assert_eq!(launched.len(), 2, "{launched:?}");
    let firings = setup.firings("spec-to-impl");
    let keys: Vec<&str> = firings
        .iter()
        .rev()
        .map(|firing| firing.occurrence.key.as_str())
        .collect();
    assert_eq!(keys, [failed_id.to_string(), next.to_string()]);
    assert_eq!(
        setup.detail(launched[0]["id"].as_i64().unwrap()).await["trigger"]["key"],
        failed_id.to_string()
    );
    std::fs::write(&hold, "").unwrap();
}

#[tokio::test]
async fn a_workflow_failed_by_a_format_mismatch_launches_nothing_for_a_workflow_end_trigger_watching_done()
 {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    let reply = setup.repo.parent().unwrap().join("reply");
    let hold = setup.release_path("impl");
    std::fs::write(&reply, "Un paragraphe en français").unwrap();
    setup.write_template(
        "flow",
        &template_of(&[step_with(
            "spec",
            "omp",
            &format!("do spec FAKE_REPLY_FILE={}", reply.display()),
            "deliverable_format: '^issue-'",
        )]),
    );
    setup.write_template("impl", &impl_template(&hold));
    setup.write_trigger("spec-to-impl", SPEC_TO_IMPL);
    setup
        .arm(
            "spec-to-impl",
            json!({ "new_worktree": { "from": "origin/main" } }),
        )
        .await;

    let failed = setup.run_flow("drifting").await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    // The trigger saw that Workflow end: the next one to end is the first
    // one it fires for.
    std::fs::write(&reply, "issue-42").unwrap();
    let next = setup.run_flow("steady").await["id"].as_i64().unwrap();

    let launched = setup.workflows_of("impl", 1).await;
    assert_eq!(launched.len(), 1, "{launched:?}");
    let firings = setup.firings("spec-to-impl");
    assert_eq!(firings.len(), 1, "{firings:?}");
    assert_eq!(firings[0].occurrence.key, next.to_string());
    std::fs::write(&hold, "").unwrap();
}

#[tokio::test]
async fn a_workflow_end_trigger_watching_failed_does_not_hand_on_the_deliverable_of_a_step_that_failed_its_format()
 {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    let reply = setup.repo.parent().unwrap().join("reply");
    let hold = setup.release_path("impl");
    std::fs::write(&reply, "Un paragraphe en français").unwrap();
    setup.write_template(
        "flow",
        &template_of(&[step_with(
            "spec",
            "omp",
            &format!("do spec FAKE_REPLY_FILE={}", reply.display()),
            "deliverable_format: '^issue-'",
        )]),
    );
    setup.write_template("impl", &impl_template(&hold));
    setup.write_trigger(
        "spec-to-impl",
        &SPEC_TO_IMPL
            .replace(
                "    template: flow\n",
                "    template: flow\n    status: [failed]\n",
            )
            .replace("{{deliverable-spec}}", "[{{deliverable-spec}}]"),
    );
    setup
        .arm(
            "spec-to-impl",
            json!({ "new_worktree": { "from": "origin/main" } }),
        )
        .await;

    let failed = setup.run_flow("drifting").await;

    assert_eq!(failed["status"], "failed", "{failed:#}");
    let launched = setup.workflows_of("impl", 1).await;
    let detail = setup.detail(launched[0]["id"].as_i64().unwrap()).await;
    // The failed step keeps its deliverable, but the trigger gets none.
    assert_eq!(
        deliverable(&failed, "spec"),
        "Un paragraphe en français",
        "{failed:#}"
    );
    assert_eq!(detail["inputs"][0]["text"], "[]", "{detail:#}");
    std::fs::write(&hold, "").unwrap();
}

#[tokio::test]
async fn a_trigger_without_a_name_names_its_workflow_after_itself_and_the_launch_time_on_its_clock()
{
    let at = chrono::DateTime::parse_from_rfc3339("2026-03-14T12:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let setup = Setup::faked_at(Clock::from_fn(move || at)).await;
    let (_, hold, _) = setup.armed_spec_to_impl().await;
    setup.write_trigger(
        "spec-to-impl",
        &SPEC_TO_IMPL.replace("name: \"impl — {{workflow-name}}\"\n", ""),
    );
    setup
        .arm(
            "spec-to-impl",
            json!({ "new_worktree": { "from": "origin/main" } }),
        )
        .await;

    setup.run_flow("first spec").await;

    let launched = setup.workflows_of("impl", 1).await;
    let name = launched[0]["name"].as_str().unwrap();
    // The launch time of the injected clock, not the day of the test run.
    assert!(name.starts_with("spec-to-impl 2026-03-1"), "{name}");
    let local = at.with_timezone(&chrono::Local);
    assert_eq!(
        name,
        format!("spec-to-impl {}", local.format("%Y-%m-%d %H:%M"))
    );
    std::fs::write(&hold, "").unwrap();
}

// --- Deferral by Subject, pending Occurrences and one refusal record per
// reason (milestone 10, spec #387, ticket #395, ADR 0043).

/// `impl` with a gate: the Workflow it launches waits for the user's approval
/// after its step, so it is `waiting` (and blocks its Subject) until then.
fn gated_impl_template() -> String {
    format!(
        "version: 1\ninputs:\n  - id: spec-issue\n    question: Which issue?\nsteps:\n{}",
        step_with(
            "build",
            "omp",
            "do build {{spec-issue}}",
            "skills: [tdd]\ngate: true"
        )
    )
}

impl Setup {
    /// The Firings of trigger `name`, oldest first, once there are `count`
    /// of them (15 seconds at most).
    async fn firings_of(
        &self,
        name: &str,
        count: usize,
    ) -> Vec<crate::trigger_store::StoredFiring> {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let mut firings = self.firings(name);
            firings.reverse();
            if firings.len() >= count {
                return firings;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {count} firings, found {firings:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn pending_keys(&self, name: &str) -> Vec<String> {
        let conn = archive::open_read_only(&self.db_path).unwrap();
        crate::trigger_store::read_pending(&conn, self.project_id, name)
            .unwrap()
            .into_iter()
            .map(|pending| pending.occurrence.key)
            .collect()
    }

    /// Subscribes to the trigger changes once the Workflows launched so far
    /// may no longer announce one: they may still do so on a slow machine, so
    /// it drains the channel until it has been quiet for a while.
    async fn quiet_trigger_changes(
        &self,
    ) -> broadcast::Receiver<crate::trigger_store::TriggerChange> {
        let mut changes = self.state.trigger_changes.subscribe();
        loop {
            match tokio::time::timeout(Duration::from_millis(500), changes.recv()).await {
                Err(_) | Ok(Err(broadcast::error::RecvError::Closed)) => break,
                Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
            }
        }
        changes
    }

    /// Puts an Occurrence among the trigger's pending ones, as a deferral
    /// leaves it in the Archive.
    fn seed_pending(&self, name: &str, key: &str, subject: &str, values: &[(&str, &str)]) {
        let (reply, answer) = std::sync::mpsc::channel();
        self.state
            .writer
            .send(crate::writer::WriterRequest::UpdateTriggerPending {
                project_id: self.project_id,
                name: name.to_string(),
                add: vec![occurrence(key, subject, values)],
                drop: Vec::new(),
                reply,
            })
            .unwrap();
        answer.recv().unwrap().unwrap();
    }
}

fn occurrence(
    key: &str,
    subject: &str,
    values: &[(&str, &str)],
) -> crate::trigger_store::Occurrence {
    crate::trigger_store::Occurrence {
        key: key.to_string(),
        subject: Some(subject.to_string()),
        values: values
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    }
}

#[tokio::test]
async fn a_pending_occurrence_waits_while_its_subjects_workflow_waits_for_its_gate_then_launches_when_it_ends()
 {
    let setup = Setup::faked().await;
    let main = setup.git_init_with_origin();
    assert!(!main.is_empty());
    let reply = setup.repo.parent().unwrap().join("reply");
    std::fs::write(&reply, "issue-42").unwrap();
    setup.write_template("flow", &spec_template(&reply, None));
    setup.write_template("impl", &gated_impl_template());
    setup.write_trigger("spec-to-impl", SPEC_TO_IMPL);
    setup
        .arm(
            "spec-to-impl",
            json!({ "new_worktree": { "from": "origin/main" } }),
        )
        .await;
    let first = setup.run_flow("first").await["id"].as_i64().unwrap();
    let blocking = setup.workflows_of("impl", 1).await[0]["id"]
        .as_i64()
        .unwrap();
    setup.waiting(blocking, "build").await;
    // A second Occurrence of the same Subject was deferred earlier.
    setup.seed_pending(
        "spec-to-impl",
        "late",
        &first.to_string(),
        &[
            ("workflow-name", "late comment"),
            ("deliverable-spec", "issue-43"),
        ],
    );

    // Another Workflow ends meanwhile: its own Subject launches, while the
    // pending Occurrence stays pending and consumed nothing.
    let second = setup.run_flow("second").await["id"].as_i64().unwrap();
    let other = setup.workflows_of("impl", 2).await[1]["id"]
        .as_i64()
        .unwrap();
    assert_eq!(setup.pending_keys("spec-to-impl"), ["late"]);
    let keys: Vec<String> = setup
        .consumed_keys("spec-to-impl")
        .into_iter()
        .map(|key| key.key)
        .collect();
    assert_eq!(keys, [first.to_string(), second.to_string()]);
    assert_eq!(setup.workflows_of("impl", 2).await.len(), 2);

    // The blocking Workflow leaves `waiting`: the pending one is retried.
    let (status, body) = setup.approve(blocking, "build").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let launched = setup.workflows_of("impl", 3).await;
    let late = setup.detail(launched[2]["id"].as_i64().unwrap()).await;
    assert_eq!(late["name"], "impl — late comment", "{late:#}");
    assert_eq!(late["inputs"][0]["text"], "issue-43");
    assert_eq!(late["trigger"]["key"], "late");
    assert_eq!(late["trigger"]["subject"], first.to_string());
    assert_eq!(setup.pending_keys("spec-to-impl"), Vec::<String>::new());
    let firings = setup.firings_of("spec-to-impl", 3).await;
    let last = &firings[2];
    assert_eq!(last.outcome, crate::trigger_store::FiringOutcome::Launched);
    assert_eq!(last.occurrence.key, "late");
    assert_eq!(last.consumed_keys, ["late"]);
    assert!(
        setup
            .consumed_keys("spec-to-impl")
            .iter()
            .any(|key| key.key == "late")
    );
    for id in [other, launched[2]["id"].as_i64().unwrap()] {
        setup.approve(id, "build").await;
    }
}

#[tokio::test]
async fn the_trigger_detail_lists_its_firings_pending_occurrences_and_check_failures_newest_first()
{
    let setup = Setup::faked().await;
    let (_, hold, _) = setup.armed_spec_to_impl().await;
    let empty = setup.trigger("spec-to-impl").await;
    assert_eq!(empty["firings"], json!([]), "{empty:#}");
    assert_eq!(empty["pending"], json!([]));
    assert_eq!(empty["failures"], json!([]));

    let first = setup.run_flow("first").await["id"].as_i64().unwrap();
    let launched = setup.workflows_of("impl", 1).await[0]["id"]
        .as_i64()
        .unwrap();
    setup.seed_pending(
        "spec-to-impl",
        "late",
        &first.to_string(),
        &[("workflow-name", "late comment")],
    );
    for reason in ["timeout", "unreadable output"] {
        let (reply, answer) = std::sync::mpsc::channel();
        setup
            .state
            .writer
            .send(crate::writer::WriterRequest::RecordTriggerCheckFailure {
                project_id: setup.project_id,
                name: "spec-to-impl".to_string(),
                reason: reason.to_string(),
                reply,
            })
            .unwrap();
        answer.recv().unwrap().unwrap();
    }

    let detail = setup.trigger("spec-to-impl").await;

    let firings = detail["firings"].as_array().unwrap();
    assert_eq!(firings.len(), 1, "{detail:#}");
    let firing = &firings[0];
    assert_eq!(firing["id"], setup.firings("spec-to-impl")[0].id);
    assert_eq!(firing["key"], first.to_string());
    assert_eq!(firing["subject"], first.to_string());
    assert_eq!(firing["outcome"], "launched");
    assert_eq!(firing["reason"], Value::Null);
    assert_eq!(firing["workflow_id"], launched);
    assert_eq!(firing["lapsed"], false);
    assert_eq!(firing["values"]["workflow-status"], "done");
    assert!(firing["at"].as_str().is_some(), "{firing:#}");
    let pending = detail["pending"].as_array().unwrap();
    assert_eq!(pending.len(), 1, "{detail:#}");
    assert_eq!(pending[0]["key"], "late");
    assert_eq!(pending[0]["subject"], first.to_string());
    assert_eq!(pending[0]["values"]["workflow-name"], "late comment");
    assert!(pending[0]["found_at"].as_str().is_some());
    let reasons: Vec<&str> = detail["failures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["reason"].as_str().unwrap())
        .collect();
    assert_eq!(reasons, ["unreadable output", "timeout"]);
    assert!(detail["failures"][0]["at"].as_str().is_some());
    // The row's latest failure is the newest one.
    assert_eq!(detail["latest_failure"]["reason"], "unreadable output");
    std::fs::write(&hold, "").unwrap();
    setup.finished(launched).await;
}

#[tokio::test]
async fn a_refused_launch_keeps_its_key_unconsumed_and_is_recorded_once_per_reason_and_a_refused_workflow_end_is_lost()
 {
    let setup = Setup::faked().await;
    let (_, hold, _) = setup.armed_spec_to_impl_from("feature").await;
    // The Start point the trigger was armed on is gone: every launch is
    // refused for the same reason.
    setup.git(&["branch", "-D", "feature"]);

    let first = setup.run_flow("first").await["id"].as_i64().unwrap();
    setup.run_flow("second").await;
    setup.run_flow("third").await;
    // A refusal that is not recorded leaves nothing to wait for: give the
    // manager time to check the last end before the branch comes back.
    tokio::time::sleep(Duration::from_millis(500)).await;
    setup.push_branch("feature");
    let fourth = setup.run_flow("fourth").await["id"].as_i64().unwrap();
    setup.workflows_of("impl", 1).await;

    let firings = setup.firings_of("spec-to-impl", 2).await;
    assert_eq!(firings.len(), 2, "{firings:?}");
    let refused = &firings[0];
    assert_eq!(
        refused.outcome,
        crate::trigger_store::FiringOutcome::Refused
    );
    assert_eq!(refused.occurrence.key, first.to_string());
    assert!(
        refused
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("feature"),
        "{refused:?}"
    );
    assert_eq!(refused.workflow_id, None);
    assert!(refused.lapsed, "a refused Workflow end does not come back");
    assert!(refused.consumed_keys.is_empty());
    assert_eq!(
        firings[1].outcome,
        crate::trigger_store::FiringOutcome::Launched
    );
    assert_eq!(firings[1].occurrence.key, fourth.to_string());
    // No refused key was consumed.
    let keys: Vec<String> = setup
        .consumed_keys("spec-to-impl")
        .into_iter()
        .map(|key| key.key)
        .collect();
    assert_eq!(keys, [fourth.to_string()]);

    // The launch forgot the last reason: the same refusal is recorded again.
    setup.git(&["branch", "-D", "feature"]);
    let fifth = setup.run_flow("fifth").await["id"].as_i64().unwrap();
    let firings = setup.firings_of("spec-to-impl", 3).await;
    assert_eq!(firings.len(), 3, "{firings:?}");
    assert_eq!(
        firings[2].outcome,
        crate::trigger_store::FiringOutcome::Refused
    );
    assert_eq!(firings[2].occurrence.key, fifth.to_string());
    std::fs::write(&hold, "").unwrap();
}

#[tokio::test]
async fn a_refused_launch_of_pending_occurrences_keeps_nothing_pending_whether_recorded_or_not() {
    let setup = Setup::faked().await;
    setup.armed_spec_to_impl_from("feature").await;
    setup.git(&["branch", "-D", "feature"]);
    setup.seed_pending("spec-to-impl", "early", "77", &[("workflow-name", "early")]);

    // The refusal is recorded, and the pending Occurrence goes with it.
    setup.run_flow("first").await;
    let firings = setup.firings_of("spec-to-impl", 1).await;
    assert_eq!(
        firings[0].outcome,
        crate::trigger_store::FiringOutcome::Refused
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    while !setup.pending_keys("spec-to-impl").is_empty() {
        assert!(
            Instant::now() < deadline,
            "the refused pending Occurrence was kept"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Refused again for the same reason, not recorded: still nothing pending.
    setup.seed_pending("spec-to-impl", "late", "78", &[("workflow-name", "late")]);
    setup.run_flow("second").await;
    let deadline = Instant::now() + Duration::from_secs(15);
    while !setup.pending_keys("spec-to-impl").is_empty() {
        assert!(
            Instant::now() < deadline,
            "the refused pending Occurrence was kept"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(setup.firings("spec-to-impl").len(), 1);
    assert!(setup.consumed_keys("spec-to-impl").is_empty());
}

#[tokio::test]
async fn a_pending_occurrence_left_when_serve_stopped_is_retried_when_it_starts_again() {
    let setup = Setup::faked().await;
    let (_, hold, _) = setup.armed_spec_to_impl().await;
    // The Occurrence is left pending while `serve` is off, so the one that
    // was arming the trigger cannot launch it before the stop.
    let project_id = setup.project_id;
    let setup = setup
        .restarted_with(|conn, id| {
            assert_eq!(id, project_id);
            crate::trigger_store::update_pending(
                conn,
                id,
                "spec-to-impl",
                &[occurrence(
                    "late",
                    "77",
                    &[("workflow-name", "late"), ("deliverable-spec", "issue-43")],
                )],
                &[],
                chrono::Utc::now(),
            )
            .unwrap();
        })
        .await;

    let launched = setup.workflows_of("impl", 1).await;
    let detail = setup.detail(launched[0]["id"].as_i64().unwrap()).await;
    assert_eq!(detail["trigger"]["key"], "late", "{detail:#}");
    assert!(setup.pending_keys("spec-to-impl").is_empty());
    std::fs::write(&hold, "").unwrap();
}

// --- A cron trigger launches Workflows (milestone 10, spec #387, ticket #396,
// ADR 0042): the manager's cron timer reads the injected clock, so a test
// moves time instead of waiting for it.

/// Launches a `nightly` Workflow at each due time (every minute, in the local
/// time of the machine), the due time as its input.
const EVERY_MINUTE: &str = "\
version: 1
description: Every minute
when:
  cron: \"* * * * *\"
template: nightly
name: \"night {{scheduled-at}}\"
inputs:
  stamp: \"{{scheduled-at}}\"
";

/// The launched template: one step that holds on `hold` and receives the
/// `stamp` input in its prompt, with a skill.
fn nightly_template(hold: &Path) -> String {
    format!(
        "version: 1\ninputs:\n  - id: stamp\n    question: When?\nsteps:\n{}",
        step_with(
            "build",
            "omp",
            &format!("do build FAKE_WAIT_UNTIL={} {{{{stamp}}}}", hold.display()),
            "skills: [tdd]"
        )
    )
}

/// A clock a test moves: its time, in seconds since the epoch.
fn manual_clock(start: chrono::DateTime<chrono::Utc>) -> (Clock, std::sync::Arc<AtomicI64>) {
    let seconds = std::sync::Arc::new(AtomicI64::new(start.timestamp()));
    let read = std::sync::Arc::clone(&seconds);
    let clock = Clock::from_fn(move || {
        chrono::DateTime::from_timestamp(read.load(Ordering::SeqCst), 0).unwrap()
    });
    (clock, seconds)
}

fn move_clock(seconds: &AtomicI64, to: chrono::DateTime<chrono::Utc>) {
    seconds.store(to.timestamp(), Ordering::SeqCst);
}

/// The first minute boundary strictly after `at`.
fn next_minute(at: chrono::DateTime<chrono::Utc>) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::from_timestamp((at.timestamp() / 60 + 1) * 60, 0).unwrap()
}

/// How a due time reads as an Occurrence key: RFC 3339 with the offset of the
/// machine's local time.
fn local_key(due: chrono::DateTime<chrono::Utc>) -> String {
    due.with_timezone(&chrono::Local)
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

fn local_stamp(due: chrono::DateTime<chrono::Utc>) -> String {
    due.with_timezone(&chrono::Local)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

impl Setup {
    /// A repository with the template `nightly` (holding until the returned
    /// file exists) and the trigger `every-minute`, armed in a new Workflow
    /// worktree from `from`, on a clock that starts `offset` from the real
    /// time. Gives the clock's handle, the file and the Arming's date.
    async fn armed_every_minute(
        offset: chrono::Duration,
        from: &str,
    ) -> (
        Setup,
        Arc<AtomicI64>,
        PathBuf,
        chrono::DateTime<chrono::Utc>,
    ) {
        let (clock, seconds) = manual_clock(chrono::Utc::now() + offset);
        let setup = Setup::faked_at(clock).await;
        setup.git_init_with_origin();
        if from != "origin/main" {
            setup.push_branch(from);
        }
        let hold = setup.release_path("nightly");
        setup.write_template("nightly", &nightly_template(&hold));
        setup.write_trigger("every-minute", EVERY_MINUTE);
        let armed = setup
            .arm("every-minute", json!({ "new_worktree": { "from": from } }))
            .await;
        let armed_at = chrono::DateTime::parse_from_rfc3339(armed["armed_at"].as_str().unwrap())
            .unwrap()
            .with_timezone(&chrono::Utc);
        (setup, seconds, hold, armed_at)
    }
}

#[tokio::test]
async fn a_cron_due_time_launches_a_workflow_in_a_new_worktree_with_its_link_firing_and_key() {
    let (setup, seconds, hold, armed_at) =
        Setup::armed_every_minute(chrono::Duration::minutes(-10), "origin/main").await;

    // The due times before the Arming do not count.
    move_clock(&seconds, armed_at - chrono::Duration::seconds(60));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(setup.workflows().await, json!([]));
    assert!(setup.firings("every-minute").is_empty());

    let due = next_minute(armed_at);
    move_clock(&seconds, due + chrono::Duration::seconds(5));

    let launched = setup.workflows_of("nightly", 1).await;
    let id = launched[0]["id"].as_i64().unwrap();
    let detail = setup.detail(id).await;
    // The due time fills `{{scheduled-at}}` on the machine's local time.
    assert_eq!(
        detail["name"],
        format!("night {}", local_stamp(due)),
        "{detail:#}"
    );
    assert_eq!(detail["inputs"][0]["text"], local_stamp(due));
    let dir = PathBuf::from(detail["cwd"].as_str().unwrap());
    assert_eq!(
        dir.parent().unwrap(),
        setup.workflow_worktrees.join(setup.project_id.to_string())
    );
    let firings = setup.firings("every-minute");
    assert_eq!(firings.len(), 1, "{firings:?}");
    assert_eq!(
        firings[0].outcome,
        crate::trigger_store::FiringOutcome::Launched
    );
    assert_eq!(firings[0].workflow_id, Some(id));
    assert_eq!(firings[0].occurrence.key, local_key(due));
    assert_eq!(
        detail["trigger"],
        json!({
            "name": "every-minute",
            "key": local_key(due),
            "subject": null,
            "firing_id": firings[0].id
        })
    );
    let keys = setup.consumed_keys("every-minute");
    assert_eq!(keys.len(), 1, "{keys:?}");
    assert_eq!(keys[0].key, local_key(due));
    assert_eq!(keys[0].firing_id, Some(firings[0].id));
    std::fs::write(&hold, "").unwrap();
    setup.finished(id).await;
}

#[tokio::test]
async fn a_cron_due_time_while_the_previous_workflow_runs_lapses_and_the_next_one_launches() {
    let (setup, seconds, hold, armed_at) =
        Setup::armed_every_minute(chrono::Duration::minutes(-10), "origin/main").await;
    let first_due = next_minute(armed_at);
    move_clock(&seconds, first_due + chrono::Duration::seconds(5));
    let running = setup.workflows_of("nightly", 1).await[0]["id"]
        .as_i64()
        .unwrap();

    // Two more due times pass while the Workflow still runs.
    let lapsed_due = first_due + chrono::Duration::seconds(60);
    move_clock(&seconds, lapsed_due + chrono::Duration::seconds(5));
    let firings = setup.firings_of("every-minute", 2).await;

    assert_eq!(firings.len(), 2, "{firings:?}");
    let lapsed = &firings[1];
    assert_eq!(
        lapsed.outcome,
        crate::trigger_store::FiringOutcome::Deferred
    );
    assert_eq!(lapsed.occurrence.key, local_key(lapsed_due));
    assert!(lapsed.lapsed, "{lapsed:?}");
    assert_eq!(lapsed.workflow_id, None);
    // It is not kept pending, its key is not consumed and no Workflow was made.
    assert_eq!(setup.pending_keys("every-minute"), Vec::<String>::new());
    let keys: Vec<String> = setup
        .consumed_keys("every-minute")
        .into_iter()
        .map(|key| key.key)
        .collect();
    assert_eq!(keys, [local_key(first_due)]);
    assert_eq!(setup.workflows_of("nightly", 1).await.len(), 1);

    // Once the Workflow ended nothing is waiting for it: the next due time
    // launches again.
    std::fs::write(&hold, "").unwrap();
    setup.finished(running).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(setup.workflows_of("nightly", 1).await.len(), 1);
    let next_due = lapsed_due + chrono::Duration::seconds(60);
    move_clock(&seconds, next_due + chrono::Duration::seconds(5));
    let launched = setup.workflows_of("nightly", 2).await;
    let detail = setup.detail(launched[1]["id"].as_i64().unwrap()).await;
    assert_eq!(detail["trigger"]["key"], local_key(next_due), "{detail:#}");
}

#[tokio::test]
async fn a_refused_cron_due_time_is_lost_and_recorded_once_for_the_same_reason() {
    let (setup, seconds, hold, armed_at) =
        Setup::armed_every_minute(chrono::Duration::minutes(-10), "feature").await;
    // The Start point the trigger was armed on is gone: every launch is
    // refused for the same reason.
    setup.git(&["branch", "-D", "feature"]);
    let first_due = next_minute(armed_at);

    move_clock(&seconds, first_due + chrono::Duration::seconds(5));
    let firings = setup.firings_of("every-minute", 1).await;
    move_clock(&seconds, first_due + chrono::Duration::seconds(60 + 5));
    tokio::time::sleep(Duration::from_millis(500)).await;

    // The second due time was refused for the same reason: not recorded again.
    assert_eq!(setup.firings("every-minute").len(), 1);
    let refused = &firings[0];
    assert_eq!(
        refused.outcome,
        crate::trigger_store::FiringOutcome::Refused
    );
    assert_eq!(refused.occurrence.key, local_key(first_due));
    assert!(
        refused
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("feature"),
        "{refused:?}"
    );
    assert!(refused.lapsed, "a refused due time does not come back");
    assert_eq!(setup.consumed_keys("every-minute").len(), 0);
    assert_eq!(setup.workflows().await, json!([]));
    assert!(!hold.exists());
}

#[tokio::test]
async fn the_due_times_missed_while_serve_was_off_are_not_caught_up() {
    // `serve` starts three days after the Arming: the manager's clock starts
    // there, and every due time in between passed while it was off.
    let (setup, seconds, hold, _) =
        Setup::armed_every_minute(chrono::Duration::days(3), "origin/main").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(setup.workflows().await, json!([]));
    assert!(setup.firings("every-minute").is_empty());

    let started = chrono::DateTime::from_timestamp(seconds.load(Ordering::SeqCst), 0).unwrap();
    let due = next_minute(started);
    move_clock(&seconds, due + chrono::Duration::seconds(5));

    let launched = setup.workflows_of("nightly", 1).await;
    let id = launched[0]["id"].as_i64().unwrap();
    let detail = setup.detail(id).await;
    assert_eq!(detail["trigger"]["key"], local_key(due), "{detail:#}");
    assert_eq!(setup.firings("every-minute").len(), 1);
    std::fs::write(&hold, "").unwrap();
    setup.finished(id).await;
}

// --- A cron due time reached is the trigger's Last check (milestone 10a, spec
// #407, ticket #416, ADR 0047): dated at the due time, not at the tick.

#[tokio::test]
async fn a_cron_due_time_reached_is_the_last_check_dated_at_the_due_time_and_survives_a_restart() {
    let (setup, seconds, hold, armed_at) =
        Setup::armed_every_minute(chrono::Duration::minutes(-10), "origin/main").await;
    assert_eq!(setup.arming_of("every-minute").last_check, None);
    let mut changes = setup.state.trigger_changes.subscribe();
    let due = next_minute(armed_at);

    // The timer notices the due time 5 seconds late: the Last check says 03:00
    // and not 03:00:05, and the open pages are told.
    move_clock(&seconds, due + chrono::Duration::seconds(5));
    next_change_of(&mut changes, "every-minute").await;

    let arming = setup
        .arming_when("every-minute", "the due time to be recorded", |arming| {
            arming.last_check.is_some()
        })
        .await;
    assert_eq!(arming.last_check, Some(found_check(due, 1)));
    assert_eq!(arming.check_started_at, None);
    assert!(!arming.check_in_progress);

    // Nothing is checked while the trigger is paused: the value read back
    // after a restart is the one the Archive kept.
    setup.pause(true).await;
    let id = setup.workflows_of("nightly", 1).await[0]["id"]
        .as_i64()
        .unwrap();
    std::fs::write(&hold, "").unwrap();
    setup.finished(id).await;
    let setup = setup.restarted().await;
    assert_eq!(
        setup.arming_of("every-minute").last_check,
        Some(found_check(due, 1))
    );
}

#[tokio::test]
async fn a_cron_due_time_deferred_because_its_workflow_still_runs_is_still_the_last_check() {
    let (setup, seconds, hold, armed_at) =
        Setup::armed_every_minute(chrono::Duration::minutes(-10), "origin/main").await;
    let first_due = next_minute(armed_at);
    move_clock(&seconds, first_due + chrono::Duration::seconds(5));
    let running = setup.workflows_of("nightly", 1).await[0]["id"]
        .as_i64()
        .unwrap();

    let second_due = first_due + chrono::Duration::seconds(60);
    move_clock(&seconds, second_due + chrono::Duration::seconds(5));
    let firings = setup.firings_of("every-minute", 2).await;

    assert_eq!(
        firings[1].outcome,
        crate::trigger_store::FiringOutcome::Deferred
    );
    let arming = setup
        .arming_when("every-minute", "the deferred due time", |arming| {
            arming.last_check == Some(found_check(second_due, 1))
        })
        .await;
    assert_eq!(arming.last_check, Some(found_check(second_due, 1)));
    std::fs::write(&hold, "").unwrap();
    setup.finished(running).await;
}

#[tokio::test]
async fn a_cron_due_time_lost_during_the_pause_or_while_the_trigger_needs_review_is_not_a_last_check()
 {
    let (setup, seconds, hold, armed_at) =
        Setup::armed_every_minute(chrono::Duration::minutes(-10), "origin/main").await;
    let first_due = next_minute(armed_at);
    move_clock(&seconds, first_due + chrono::Duration::seconds(5));
    let running = setup.workflows_of("nightly", 1).await[0]["id"]
        .as_i64()
        .unwrap();
    setup
        .arming_when("every-minute", "the first due time", |arming| {
            arming.last_check.is_some()
        })
        .await;
    std::fs::write(&hold, "").unwrap();
    setup.finished(running).await;

    // A due time reached during the Trigger pause is lost.
    setup.pause(true).await;
    let paused_due = first_due + chrono::Duration::seconds(60);
    move_clock(&seconds, paused_due + chrono::Duration::seconds(5));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        setup.arming_of("every-minute").last_check,
        Some(found_check(first_due, 1))
    );

    // So is one reached while the trigger needs review.
    setup.pause(false).await;
    setup.write_trigger(
        "every-minute",
        &format!("{EVERY_MINUTE}# a change nobody read\n"),
    );
    assert_eq!(setup.trigger("every-minute").await["state"], "needs_review");
    let review_due = paused_due + chrono::Duration::seconds(60);
    move_clock(&seconds, review_due + chrono::Duration::seconds(5));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        setup.arming_of("every-minute").last_check,
        Some(found_check(first_due, 1))
    );
}

// --- A Manual check of a cron trigger (milestone 10d, spec #449, ticket #451):
// "Check now" makes an Occurrence at once and leaves the Next due time alone.

impl Setup {
    /// `POST .../triggers/{name}/check`: the status and the body.
    async fn check_now(&self, name: &str) -> (StatusCode, String) {
        self.send(
            "POST",
            &format!("/api/projects/{}/triggers/{name}/check", self.project_id),
            None,
        )
        .await
    }

    async fn manual_check_of(&self, name: &str) -> Value {
        self.trigger(name).await["manual_check"].clone()
    }
}

fn clock_time(seconds: &AtomicI64) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::from_timestamp(seconds.load(Ordering::SeqCst), 0).unwrap()
}

#[tokio::test]
async fn a_manual_check_of_a_cron_trigger_launches_at_once_with_the_click_time_and_leaves_the_next_due_time_alone()
 {
    let (setup, seconds, hold, armed_at) =
        Setup::armed_every_minute(chrono::Duration::minutes(-10), "origin/main").await;
    let clicked = clock_time(&seconds);
    let mut changes = setup.state.trigger_changes.subscribe();

    let (status, body) = setup.check_now("every-minute").await;

    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body, "");
    let launched = setup.workflows_of("nightly", 1).await;
    let id = launched[0]["id"].as_i64().unwrap();
    let detail = setup.detail(id).await;
    let key = format!("manual:{}", local_key(clicked));
    assert_eq!(
        detail["inputs"][0]["text"],
        local_stamp(clicked),
        "{detail:#}"
    );
    assert_eq!(detail["trigger"]["key"], key.as_str(), "{detail:#}");
    assert_eq!(detail["trigger"]["subject"], Value::Null);
    let firings = setup.firings("every-minute");
    assert_eq!(firings.len(), 1, "{firings:?}");
    assert_eq!(
        firings[0].outcome,
        crate::trigger_store::FiringOutcome::Launched
    );
    assert!(firings[0].manual, "{:?}", firings[0]);
    assert_eq!(firings[0].occurrence.key, key);
    let keys: Vec<String> = setup
        .consumed_keys("every-minute")
        .into_iter()
        .map(|key| key.key)
        .collect();
    assert_eq!(keys, [key]);
    next_change_of(&mut changes, "every-minute").await;
    let arming = setup
        .arming_when(
            "every-minute",
            "the manual check to be recorded",
            |arming| arming.last_check.is_some(),
        )
        .await;
    let mut last_check = found_check(clicked, 1);
    last_check.manual = true;
    assert_eq!(arming.last_check, Some(last_check));
    let detail_after = setup.trigger("every-minute").await;
    assert_eq!(detail_after["last_check"]["manual"], true);
    assert_eq!(detail_after["firings"][0]["manual"], true);

    // The Next due time did not move: it still launches.
    std::fs::write(&hold, "").unwrap();
    setup.finished(id).await;
    let due = next_minute(armed_at);
    move_clock(&seconds, due + chrono::Duration::seconds(5));
    let launched = setup.workflows_of("nightly", 2).await;
    let detail = setup.detail(launched[1]["id"].as_i64().unwrap()).await;
    assert_eq!(detail["trigger"]["key"], local_key(due), "{detail:#}");
}

#[tokio::test]
async fn a_manual_check_of_a_cron_trigger_follows_the_due_time_rules_and_lapses_while_its_workflow_runs()
 {
    let (setup, seconds, hold, _) =
        Setup::armed_every_minute(chrono::Duration::minutes(-10), "origin/main").await;
    assert_eq!(
        setup.check_now("every-minute").await.0,
        StatusCode::ACCEPTED
    );
    let running = setup.workflows_of("nightly", 1).await[0]["id"]
        .as_i64()
        .unwrap();

    move_clock(
        &seconds,
        clock_time(&seconds) + chrono::Duration::seconds(7),
    );
    assert_eq!(
        setup.check_now("every-minute").await.0,
        StatusCode::ACCEPTED
    );

    let firings = setup.firings_of("every-minute", 2).await;
    assert_eq!(
        firings[1].outcome,
        crate::trigger_store::FiringOutcome::Deferred
    );
    assert!(firings[1].lapsed, "{:?}", firings[1]);
    assert!(firings[1].manual, "{:?}", firings[1]);
    assert_eq!(setup.pending_keys("every-minute"), Vec::<String>::new());
    assert_eq!(setup.workflows_of("nightly", 1).await.len(), 1);
    std::fs::write(&hold, "").unwrap();
    setup.finished(running).await;
}

#[tokio::test]
async fn a_manual_check_is_refused_while_paused_while_the_trigger_needs_review_or_while_it_is_not_armed()
 {
    let (setup, _, _, _) =
        Setup::armed_every_minute(chrono::Duration::minutes(-10), "origin/main").await;
    assert_eq!(
        setup.manual_check_of("every-minute").await,
        json!({ "available": true, "reason": null })
    );

    setup.pause(true).await;
    let (status, body) = setup.check_now("every-minute").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        setup.manual_check_of("every-minute").await,
        json!({ "available": false, "reason": "paused" })
    );
    setup.pause(false).await;

    setup.write_trigger(
        "every-minute",
        &format!("{EVERY_MINUTE}# a change nobody read\n"),
    );
    let (status, body) = setup.check_now("every-minute").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        setup.manual_check_of("every-minute").await,
        json!({ "available": false, "reason": "needs_review" })
    );

    setup.write_trigger("other", EVERY_MINUTE);
    let (status, body) = setup.check_now("other").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        setup.manual_check_of("other").await,
        json!({ "available": false, "reason": "not_armed" })
    );
    assert_eq!(setup.workflows().await, json!([]));
    assert!(setup.firings("every-minute").is_empty());
}

#[tokio::test]
async fn a_manual_check_is_refused_while_a_check_of_the_trigger_runs() {
    let (setup, _, _, _) =
        Setup::armed_every_minute(chrono::Duration::minutes(-10), "origin/main").await;
    let armed_at = setup.arming_of("every-minute").armed_at;
    let (reply, answer) = std::sync::mpsc::channel();
    setup
        .state
        .writer
        .send(crate::writer::WriterRequest::RecordTriggerCheck {
            project_id: setup.project_id,
            name: "every-minute".to_string(),
            armed_at,
            phase: crate::trigger_store::CheckPhase::Start {
                started_at: chrono::Utc::now(),
            },
            reply,
        })
        .unwrap();
    assert!(answer.recv().unwrap().unwrap());

    let (status, body) = setup.check_now("every-minute").await;

    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        setup.manual_check_of("every-minute").await,
        json!({ "available": false, "reason": "checking" })
    );
    assert!(setup.firings("every-minute").is_empty());
}

#[tokio::test]
async fn a_manual_check_of_an_unknown_invalid_or_workflow_end_trigger_is_404_or_422() {
    let setup = Setup::faked().await;
    setup.write_trigger("ends", SPEC_TO_IMPL);
    setup.write_trigger("broken", "version: 1\nwhen:\n  cron: \"nope\"\n");

    assert_eq!(setup.check_now("nope").await.0, StatusCode::NOT_FOUND);
    let (status, _) = setup
        .send("POST", "/api/projects/9999/triggers/ends/check", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        setup.check_now("ends").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(setup.manual_check_of("ends").await, Value::Null);
    assert_eq!(
        setup.check_now("broken").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        setup.manual_check_of("broken").await,
        json!({ "available": false, "reason": "invalid" })
    );
}

// --- Trigger pause and missed Workflow ends (milestone 10, spec #387,
// ticket #397, ADR 0043): one global switch suspends every trigger and
// outlives a restart of `serve`.

impl Setup {
    async fn pause_state(&self) -> Value {
        let (status, body) = self.get("/api/trigger-pause").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn pause(&self, paused: bool) -> Value {
        let (status, text) = self
            .send(
                "PUT",
                "/api/trigger-pause",
                Some(json!({ "paused": paused })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{text}");
        json_of(&text)
    }
}

#[tokio::test]
async fn the_trigger_pause_is_off_at_first_is_set_by_the_route_and_survives_a_restart() {
    let setup = Setup::faked().await;
    assert_eq!(
        setup.pause_state().await,
        json!({ "paused": false, "since": null })
    );

    let paused = setup.pause(true).await;

    assert_eq!(paused["paused"], true);
    let since = paused["since"].as_str().expect("a pause says since when");
    assert_eq!(setup.pause_state().await, paused);
    // Pausing again keeps the date the pause began.
    assert_eq!(setup.pause(true).await["since"], since);

    let setup = setup.restarted().await;

    assert_eq!(setup.pause_state().await, paused);
    assert_eq!(
        setup.pause(false).await,
        json!({ "paused": false, "since": null })
    );
    assert_eq!(
        setup.restarted().await.pause_state().await,
        json!({ "paused": false, "since": null })
    );
}

impl Setup {
    /// The Workflow ends trigger `name` missed, once there are `count` of
    /// them (15 seconds at most).
    async fn missed(&self, name: &str, count: usize) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let detail = self.trigger(name).await;
            let missed = detail["missed"].as_array().cloned().unwrap_or_default();
            if missed.len() >= count {
                return missed;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {count} missed ends, found {missed:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test]
async fn nothing_launches_while_paused_and_a_workflow_that_ends_then_is_recorded_as_missed() {
    let setup = Setup::faked().await;
    let (reply, hold, _) = setup.armed_spec_to_impl().await;
    setup.pause(true).await;

    let during = setup.run_flow("during the pause").await["id"]
        .as_i64()
        .unwrap();

    let missed = setup.missed("spec-to-impl", 1).await;
    assert_eq!(missed.len(), 1, "{missed:?}");
    assert_eq!(missed[0]["workflow_id"], during);
    assert_eq!(missed[0]["cause"], "paused");
    assert!(setup.firings("spec-to-impl").is_empty());
    assert!(setup.consumed_keys("spec-to-impl").is_empty());
    assert!(setup.workflows_of("impl", 0).await.is_empty());

    // Lifting the pause does not replay the end that was missed: the next
    // Workflow to end is the first one fired.
    setup.pause(false).await;
    std::fs::write(&reply, "issue-43").unwrap();
    let after = setup.run_flow("after the pause").await["id"]
        .as_i64()
        .unwrap();
    let launched = setup.workflows_of("impl", 1).await;
    let detail = setup.detail(launched[0]["id"].as_i64().unwrap()).await;
    assert_eq!(detail["trigger"]["key"], after.to_string(), "{detail:#}");
    assert_eq!(detail["inputs"][0]["text"], "issue-43");
    assert_eq!(setup.firings("spec-to-impl").len(), 1);
    assert_eq!(setup.missed("spec-to-impl", 1).await.len(), 1);
    assert_eq!(setup.workflows_of("impl", 1).await.len(), 1);
    assert!(!hold.exists());
    std::fs::write(&hold, "").unwrap();
}

impl Setup {
    /// Checks that the Workflow launched for the pending `key` carries the
    /// trigger's name and input filled from its values, and that the key
    /// left the pending ones for the consumed ones.
    async fn assert_pending_launched(&self, key: &str) {
        let launched = self.workflows_of("impl", 1).await;
        assert_eq!(launched.len(), 1, "{launched:?}");
        let detail = self.detail(launched[0]["id"].as_i64().unwrap()).await;
        assert_eq!(detail["name"], "impl — from the queue", "{detail:#}");
        assert_eq!(detail["inputs"][0]["text"], "issue-77");
        assert_eq!(detail["trigger"]["key"], key);
        assert_eq!(detail["trigger"]["subject"], "77");
        let firings = self.firings("spec-to-impl");
        assert_eq!(firings.len(), 1, "{firings:?}");
        assert_eq!(
            firings[0].outcome,
            crate::trigger_store::FiringOutcome::Launched
        );
        assert_eq!(firings[0].consumed_keys, [key]);
        let consumed: Vec<String> = self
            .consumed_keys("spec-to-impl")
            .into_iter()
            .map(|consumed| consumed.key)
            .collect();
        assert_eq!(consumed, [key]);
        assert!(self.pending_keys("spec-to-impl").is_empty());
    }
}

const QUEUED: [(&str, &str); 3] = [
    ("workflow-name", "from the queue"),
    ("workflow-status", "done"),
    ("deliverable-spec", "issue-77"),
];

#[tokio::test]
async fn a_pending_occurrence_stays_pending_while_paused_and_launches_once_the_pause_is_lifted() {
    let setup = Setup::faked().await;
    let (_, hold, _) = setup.armed_spec_to_impl().await;
    setup.pause(true).await;
    setup.seed_pending("spec-to-impl", "queued", "77", &QUEUED);

    // The manager looks at the trigger again (it was armed again) and a
    // Workflow ends, which it records as missed: both events are handled
    // before the assertions, and neither launched anything.
    setup
        .arm(
            "spec-to-impl",
            json!({ "new_worktree": { "from": "origin/main" } }),
        )
        .await;
    setup.run_flow("during the pause").await;
    setup.missed("spec-to-impl", 1).await;
    assert!(setup.workflows_of("impl", 0).await.is_empty());
    assert!(setup.firings("spec-to-impl").is_empty());
    assert_eq!(setup.pending_keys("spec-to-impl"), ["queued"]);

    setup.pause(false).await;

    setup.assert_pending_launched("queued").await;
    std::fs::write(&hold, "").unwrap();
}

#[tokio::test]
async fn a_workflow_that_ends_while_the_trigger_needs_review_is_missed_and_its_pending_occurrence_launches_once_armed_again()
 {
    let setup = Setup::faked().await;
    let (_, hold, _) = setup.armed_spec_to_impl().await;
    setup.write_trigger(
        "spec-to-impl",
        &format!("{SPEC_TO_IMPL}# a change of mind\n"),
    );
    assert_eq!(setup.trigger("spec-to-impl").await["state"], "needs_review");
    setup.seed_pending("spec-to-impl", "queued", "77", &QUEUED);

    let ended = setup.run_flow("while it needs review").await["id"]
        .as_i64()
        .unwrap();

    let missed = setup.missed("spec-to-impl", 1).await;
    assert_eq!(missed[0]["workflow_id"], ended);
    assert_eq!(missed[0]["cause"], "needs_review");
    assert!(setup.workflows_of("impl", 0).await.is_empty());
    assert!(setup.firings("spec-to-impl").is_empty());
    assert_eq!(setup.pending_keys("spec-to-impl"), ["queued"]);

    setup
        .arm(
            "spec-to-impl",
            json!({ "new_worktree": { "from": "origin/main" } }),
        )
        .await;

    setup.assert_pending_launched("queued").await;
    // The end that was missed is not replayed.
    assert_eq!(setup.missed("spec-to-impl", 1).await.len(), 1);
    std::fs::write(&hold, "").unwrap();
}

// --- A command trigger in edge mode (milestone 10, spec #387, ticket #400,
// ADR 0045): `serve` runs the command of an armed trigger every `every`, on
// the injected clock, and fires on the transition into the result `on` names.

/// Launches a `nightly` Workflow each time `./.encordia/scripts/check.sh`
/// goes red, its exit code in the name and its output as the input.
const TESTS_RED: &str = "\
version: 1
description: Fix the tests when they go red
when:
  command:
    run: [./.encordia/scripts/check.sh]
    every: 1m
    on: failure
template: nightly
name: \"fix exit {{exit-code}}\"
inputs:
  stamp: \"{{stdout}}\"
";

/// The files a fake check script works with, outside the repository.
struct CheckFiles {
    /// One line is appended at each run.
    log: PathBuf,
    /// The exit code the script ends with, when it ends by itself.
    state: PathBuf,
    /// The script waits until it exists.
    release: PathBuf,
    /// The pids of the processes it starts.
    pids: PathBuf,
    /// What a structured script prints.
    output: PathBuf,
}

impl Setup {
    /// Writes the executable script `rel` (under the repository) with `body`.
    fn write_script(&self, rel: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = self.repo.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn check_files(&self) -> CheckFiles {
        let dir = self.repo.parent().unwrap();
        let files = CheckFiles {
            log: dir.join("check-log"),
            state: dir.join("check-state"),
            release: dir.join("check-release"),
            pids: dir.join("check-pids"),
            output: dir.join("check-output"),
        };
        std::fs::write(&files.state, "0").unwrap();
        std::fs::write(&files.output, "").unwrap();
        files
    }

    /// A check that logs its run, prints a line and ends with the exit code
    /// in `state`.
    fn write_state_script(&self, files: &CheckFiles) {
        self.write_script(
            ".encordia/scripts/check.sh",
            &format!(
                "code=$(cat {})\necho run >> {}\necho \"output of the check\"\nexit $code\n",
                files.state.display(),
                files.log.display()
            ),
        );
    }

    /// How many times the check ran, once there are `count` runs (15 seconds
    /// at most).
    async fn runs(&self, files: &CheckFiles, count: usize) -> usize {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let runs = std::fs::read_to_string(&files.log).map_or(0, |log| log.lines().count());
            if runs >= count {
                return runs;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {count} runs, found {runs}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// A clocked repository with the template `nightly` and the command
    /// trigger `trigger` (its text `text`) armed in the project's root.
    async fn armed_command(
        trigger: &str,
        text: &str,
        prepare: impl FnOnce(&Setup, &CheckFiles),
    ) -> (Setup, Arc<AtomicI64>, PathBuf, CheckFiles) {
        Setup::armed_command_with(trigger, text, false, prepare).await
    }

    /// As [`Setup::armed_command`], the Arming asking for the current
    /// Occurrences too when `include_current` is set.
    async fn armed_command_with(
        trigger: &str,
        text: &str,
        include_current: bool,
        prepare: impl FnOnce(&Setup, &CheckFiles),
    ) -> (Setup, Arc<AtomicI64>, PathBuf, CheckFiles) {
        let (clock, seconds) = manual_clock(chrono::Utc::now());
        let setup = Setup::faked_at(clock).await;
        setup.git_init_with_origin();
        let hold = setup.release_path("nightly");
        setup.write_template("nightly", &nightly_template(&hold));
        let files = setup.check_files();
        prepare(&setup, &files);
        setup.write_trigger(trigger, text);
        let root = setup.repo.display().to_string();
        setup
            .arm(
                trigger,
                json!({ "cwd": root, "include_current": include_current }),
            )
            .await;
        (setup, seconds, hold, files)
    }
}

/// Moves the clock `minutes` minutes past its time.
fn advance_clock(seconds: &AtomicI64, minutes: i64) -> chrono::DateTime<chrono::Utc> {
    let to = chrono::DateTime::from_timestamp(seconds.load(Ordering::SeqCst), 0).unwrap()
        + chrono::Duration::seconds(minutes * 61);
    move_clock(seconds, to);
    to
}

#[tokio::test]
async fn an_edge_command_fires_once_on_the_transition_into_failure_and_again_after_a_new_one() {
    let (setup, seconds, hold, files) =
        Setup::armed_command("tests-red", TESTS_RED, |setup, files| {
            setup.write_state_script(files)
        })
        .await;

    // It passes: the first result after the Arming is not the one it fires on.
    setup.runs(&files, 1).await;
    advance_clock(&seconds, 1);
    setup.runs(&files, 2).await;
    assert_eq!(setup.workflows().await, json!([]));

    // It goes red: one Workflow, with the exit code and the output.
    std::fs::write(&files.state, "3").unwrap();
    let red_at = advance_clock(&seconds, 1);
    setup.runs(&files, 3).await;
    let launched = setup.workflows_of("nightly", 1).await;
    let id = launched[0]["id"].as_i64().unwrap();
    let detail = setup.detail(id).await;
    assert_eq!(detail["name"], "fix exit 3", "{detail:#}");
    assert_eq!(detail["inputs"][0]["text"], "output of the check\n");
    assert_eq!(
        detail["trigger"]["key"],
        format!("exit:3@{}", local_key(red_at)),
        "{detail:#}"
    );
    assert_eq!(detail["trigger"]["subject"], Value::Null);
    let firings = setup.firings("tests-red");
    assert_eq!(firings.len(), 1, "{firings:?}");
    assert_eq!(
        firings[0].outcome,
        crate::trigger_store::FiringOutcome::Launched
    );
    assert_eq!(setup.consumed_keys("tests-red").len(), 1);

    // It stays red, whether the Workflow still runs or not: nothing more.
    advance_clock(&seconds, 1);
    setup.runs(&files, 4).await;
    std::fs::write(&hold, "").unwrap();
    setup.finished(id).await;
    advance_clock(&seconds, 1);
    setup.runs(&files, 5).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(setup.workflows_of("nightly", 1).await.len(), 1);
    assert_eq!(setup.firings("tests-red").len(), 1);

    // Green, then red again: a new transition, a new Workflow.
    std::fs::write(&files.state, "0").unwrap();
    advance_clock(&seconds, 1);
    setup.runs(&files, 6).await;
    std::fs::write(&files.state, "1").unwrap();
    advance_clock(&seconds, 1);
    setup.runs(&files, 7).await;
    let launched = setup.workflows_of("nightly", 2).await;
    let detail = setup.detail(launched[1]["id"].as_i64().unwrap()).await;
    assert_eq!(detail["name"], "fix exit 1", "{detail:#}");
    assert_eq!(setup.firings("tests-red").len(), 2);
}

impl Setup {
    /// The detail of trigger `name` once it lists `count` check failures
    /// (15 seconds at most).
    async fn failures_of(&self, name: &str, count: usize) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let failures = self.trigger(name).await["failures"]
                .as_array()
                .unwrap()
                .clone();
            if failures.len() >= count {
                return failures;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {count} check failures, found {failures:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test]
async fn a_command_past_its_timeout_is_killed_with_its_process_group_and_is_a_check_failure() {
    let text = TESTS_RED.replace("    every: 1m\n", "    every: 1m\n    timeout: 5s\n");
    let (setup, _seconds, _hold, files) =
        Setup::armed_command("tests-red", &text, |setup, files| {
            // It ignores SIGTERM and so does the process it starts: only the
            // SIGKILL to the whole group, 3 seconds later, ends them.
            setup.write_script(
                ".encordia/scripts/check.sh",
                &format!(
                    "trap '' TERM\nsleep 300 &\necho $! > {pids}\necho $$ >> {pids}\nwait\n",
                    pids = files.pids.display()
                ),
            );
        })
        .await;

    let deadline = Instant::now() + Duration::from_secs(60);
    let pids = loop {
        let pids: Vec<i32> = std::fs::read_to_string(&files.pids)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.trim().parse().ok())
            .collect();
        if pids.len() == 2 {
            break pids;
        }
        assert!(Instant::now() < deadline, "the check did not start");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    for pid in pids {
        setup.wait_gone(pid).await;
    }

    let failures = setup.failures_of("tests-red", 1).await;
    assert_eq!(failures[0]["reason"], "timed out after 5 s");
    // The trigger is still armed and nothing was launched.
    assert_eq!(setup.trigger("tests-red").await["state"], "armed");
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn a_missing_program_is_a_check_failure_recorded_every_time_without_disarming() {
    let text = TESTS_RED.replace("./.encordia/scripts/check.sh", "no-such-program-encordia");
    let (setup, seconds, _hold, _files) = Setup::armed_command("tests-red", &text, |_, _| {}).await;

    let failures = setup.failures_of("tests-red", 1).await;
    assert_eq!(
        failures[0]["reason"],
        "program no-such-program-encordia not found on PATH"
    );
    advance_clock(&seconds, 1);
    setup.failures_of("tests-red", 2).await;
    let detail = setup.trigger("tests-red").await;
    assert_eq!(detail["state"], "armed", "{detail:#}");
    assert_eq!(detail["latest_failure"]["reason"], failures[0]["reason"]);
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn a_changed_script_needs_review_and_no_check_runs_until_it_is_armed_again() {
    let (setup, seconds, _hold, files) =
        Setup::armed_command("tests-red", TESTS_RED, |setup, files| {
            setup.write_state_script(files)
        })
        .await;
    setup.runs(&files, 1).await;
    // The script is one of the armed texts.
    let detail = setup.trigger("tests-red").await;
    let roles: Vec<&str> = detail["texts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|text| text["role"].as_str().unwrap())
        .collect();
    assert_eq!(
        roles,
        ["trigger", "template", "skill", "script"],
        "{detail:#}"
    );

    let script = setup.repo.join(".encordia/scripts/check.sh");
    let text = std::fs::read_to_string(&script).unwrap();
    std::fs::write(&script, format!("{text}# a change nobody read\n")).unwrap();
    assert_eq!(setup.trigger("tests-red").await["state"], "needs_review");
    advance_clock(&seconds, 1);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(setup.runs(&files, 1).await, 1);

    setup
        .arm(
            "tests-red",
            json!({ "cwd": setup.repo.display().to_string() }),
        )
        .await;
    setup.runs(&files, 2).await;
}

#[tokio::test]
async fn a_check_that_falls_due_while_the_previous_one_runs_is_skipped() {
    let (setup, seconds, _hold, files) =
        Setup::armed_command("tests-red", TESTS_RED, |setup, files| {
            setup.write_script(
                ".encordia/scripts/check.sh",
                &format!(
                    "echo run >> {}\nwhile [ ! -f {} ]; do sleep 0.05; done\n",
                    files.log.display(),
                    files.release.display()
                ),
            )
        })
        .await;
    setup.runs(&files, 1).await;

    advance_clock(&seconds, 1);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        setup.runs(&files, 1).await,
        1,
        "the second check overlapped"
    );

    std::fs::write(&files.release, "").unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    advance_clock(&seconds, 1);
    setup.runs(&files, 2).await;
}

// --- A command trigger in structured mode (ticket #401, ADR 0045): one JSON
// line per Occurrence, one Workflow per Subject, and a Baseline check that
// consumes what is already there when the trigger is armed.

/// Launches a `nightly` Workflow for each pull request the script prints,
/// `rebase <number>` with the title as the input.
const PRS_BEHIND: &str = "\
version: 1
description: Rebase the pull requests that are behind their base
when:
  command:
    run: [./.encordia/scripts/check.sh]
    every: 1m
    mode: structured
    values: [title]
template: nightly
name: \"rebase {{subject}}\"
inputs:
  stamp: \"{{title}}\"
";

/// One line of a structured script's output.
fn pr_line(key: &str, subject: &str, title: &str) -> String {
    format!(
        "{{\"key\":\"{key}\",\"subject\":\"{subject}\",\"values\":{{\"title\":\"{title}\"}}}}\n"
    )
}

impl Setup {
    /// A script that logs its run, ends with the exit code in `state`
    /// (after two lines on stderr) and otherwise prints `output`.
    fn write_structured_script(&self, files: &CheckFiles) {
        self.write_script(
            ".encordia/scripts/check.sh",
            &format!(
                "echo run >> {log}\ncode=$(cat {state})\nif [ \"$code\" != 0 ]; then\n  echo \"warming up\" >&2\n  echo \"gh: rate limited\" >&2\n  exit $code\nfi\ncat {output}\n",
                log = files.log.display(),
                state = files.state.display(),
                output = files.output.display()
            ),
        );
    }

    /// Whether the trigger's Arming still waits for its Baseline check.
    fn baseline_pending(&self, name: &str) -> bool {
        let conn = archive::open_read_only(&self.db_path).unwrap();
        crate::trigger_store::read_arming(&conn, self.project_id, name)
            .unwrap()
            .unwrap()
            .baseline_pending
    }

    /// The keys the trigger consumed, once there are `count` (15 seconds at
    /// most).
    async fn consumed_count(&self, name: &str, count: usize) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let keys: Vec<String> = self
                .consumed_keys(name)
                .into_iter()
                .map(|consumed| consumed.key)
                .collect();
            if keys.len() >= count {
                return keys;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {count} consumed keys, found {keys:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test]
async fn arming_a_structured_command_consumes_the_current_occurrences_without_launching_anything() {
    let (setup, seconds, _hold, files) = {
        let (clock, seconds) = manual_clock(chrono::Utc::now());
        let setup = Setup::faked_at(clock).await;
        setup.git_init_with_origin();
        let hold = setup.release_path("nightly");
        setup.write_template("nightly", &nightly_template(&hold));
        let files = setup.check_files();
        setup.write_structured_script(&files);
        std::fs::write(
            &files.output,
            format!(
                "{}{}",
                pr_line("1@a", "1", "one"),
                pr_line("2@a", "2", "two")
            ),
        )
        .unwrap();
        setup.write_trigger("prs-behind", PRS_BEHIND);
        let root = setup.repo.display().to_string();
        let armed = setup.arm("prs-behind", json!({ "cwd": root })).await;
        assert_eq!(armed["state"], "armed", "{armed:#}");
        (setup, seconds, hold, files)
    };

    // The first check consumes both and launches nothing.
    setup.runs(&files, 1).await;
    let consumed = setup.consumed_count("prs-behind", 2).await;
    assert_eq!(consumed, ["1@a", "2@a"]);
    assert!(
        setup
            .consumed_keys("prs-behind")
            .iter()
            .all(|key| key.firing_id.is_none())
    );
    assert!(!setup.baseline_pending("prs-behind"));
    advance_clock(&seconds, 1);
    setup.runs(&files, 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(setup.workflows().await, json!([]));
    assert!(setup.firings("prs-behind").is_empty());

    // A new pull request is a new Occurrence: one Workflow, for its Subject.
    std::fs::write(
        &files.output,
        format!(
            "{}{}{}",
            pr_line("1@a", "1", "one"),
            pr_line("2@a", "2", "two"),
            pr_line("3@a", "3", "three")
        ),
    )
    .unwrap();
    advance_clock(&seconds, 1);
    let launched = setup.workflows_of("nightly", 1).await;
    let detail = setup.detail(launched[0]["id"].as_i64().unwrap()).await;
    assert_eq!(detail["name"], "rebase 3", "{detail:#}");
    assert_eq!(detail["inputs"][0]["text"], "three");
    assert_eq!(detail["trigger"]["key"], "3@a");
    assert_eq!(detail["trigger"]["subject"], "3");
    assert_eq!(setup.consumed_count("prs-behind", 3).await.len(), 3);
    assert_eq!(setup.workflows_of("nightly", 1).await.len(), 1);
}

#[tokio::test]
async fn a_manual_only_trigger_is_never_checked_by_the_timer_and_has_no_baseline_check() {
    let manual_only = PRS_BEHIND.replace("    every: 1m\n", "");
    assert_ne!(manual_only, PRS_BEHIND);
    let (setup, seconds, _hold, files) =
        Setup::armed_command("prs-behind", &manual_only, |setup, files| {
            setup.write_structured_script(files);
            std::fs::write(&files.output, pr_line("1@a", "1", "one")).unwrap();
        })
        .await;

    for _ in 0..3 {
        advance_clock(&seconds, 60);
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    assert!(
        std::fs::read_to_string(&files.log).is_err(),
        "the timer started a check of a manual-only trigger"
    );
    assert!(!setup.baseline_pending("prs-behind"));
    let (status, rows) = setup
        .get(&format!("/api/projects/{}/triggers", setup.project_id))
        .await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    assert_eq!(rows[0]["state"], "armed", "{rows:#}");
    assert_eq!(rows[0]["manual_only"], true);
    assert_eq!(rows[0]["baseline_check"], false);
    assert_eq!(rows[0]["next_due"], json!(null));
    assert_eq!(rows[0]["checking_since"], json!(null));
}

#[tokio::test]
async fn include_current_launches_the_occurrences_that_are_already_there() {
    let (setup, _seconds, _hold, files) =
        Setup::armed_command_with("prs-behind", PRS_BEHIND, true, |setup, files| {
            setup.write_structured_script(files);
            std::fs::write(
                &files.output,
                format!(
                    "{}{}",
                    pr_line("1@a", "1", "one"),
                    pr_line("2@a", "2", "two")
                ),
            )
            .unwrap();
        })
        .await;

    assert!(!setup.baseline_pending("prs-behind"));
    setup.runs(&files, 1).await;
    let launched = setup.workflows_of("nightly", 2).await;
    let mut names = Vec::new();
    for row in &launched {
        names.push(
            setup.detail(row["id"].as_i64().unwrap()).await["name"]
                .as_str()
                .unwrap()
                .to_string(),
        );
    }
    names.sort();
    assert_eq!(names, ["rebase 1", "rebase 2"]);
    assert_eq!(setup.firings("prs-behind").len(), 2);
}

#[tokio::test]
async fn a_failed_baseline_check_consumes_nothing_and_the_next_one_still_launches_nothing() {
    let (setup, seconds, _hold, files) =
        Setup::armed_command("prs-behind", PRS_BEHIND, |setup, files| {
            setup.write_structured_script(files);
            std::fs::write(&files.state, "4").unwrap();
            std::fs::write(&files.output, pr_line("1@a", "1", "one")).unwrap();
        })
        .await;

    // Exit 4: a check failure with stderr's last line, the Baseline pending.
    setup.runs(&files, 1).await;
    let failures = setup.failures_of("prs-behind", 1).await;
    assert_eq!(
        failures[0]["reason"],
        "exited with code 4: gh: rate limited"
    );
    assert!(setup.consumed_keys("prs-behind").is_empty());
    assert!(setup.baseline_pending("prs-behind"));

    // It works again: the current Occurrence is consumed, nothing launches.
    std::fs::write(&files.state, "0").unwrap();
    advance_clock(&seconds, 1);
    setup.runs(&files, 2).await;
    assert_eq!(setup.consumed_count("prs-behind", 1).await, ["1@a"]);
    assert!(!setup.baseline_pending("prs-behind"));
    assert_eq!(setup.workflows().await, json!([]));

    // Only now is an Occurrence new.
    std::fs::write(
        &files.output,
        format!(
            "{}{}",
            pr_line("1@a", "1", "one"),
            pr_line("2@a", "2", "two")
        ),
    )
    .unwrap();
    advance_clock(&seconds, 1);
    let launched = setup.workflows_of("nightly", 1).await;
    assert_eq!(
        setup.detail(launched[0]["id"].as_i64().unwrap()).await["trigger"]["key"],
        "2@a"
    );
}

#[tokio::test]
async fn a_bad_structured_line_is_a_check_failure_with_its_number_and_the_other_lines_still_count()
{
    let (setup, _seconds, _hold, _files) =
        Setup::armed_command_with("prs-behind", PRS_BEHIND, true, |setup, files| {
            setup.write_structured_script(files);
            std::fs::write(
                &files.output,
                format!(
                    "{}\nthis is not json\n{}{{\"key\":\"4@a\",\"subject\":\"4\",\"values\":{{}}}}\n",
                    pr_line("1@a", "1", "one").trim_end(),
                    pr_line("3@a", "3", "three")
                ),
            )
            .unwrap();
        })
        .await;

    // The good lines launch their Workflows.
    let launched = setup.workflows_of("nightly", 2).await;
    let mut keys = Vec::new();
    for row in &launched {
        keys.push(
            setup.detail(row["id"].as_i64().unwrap()).await["trigger"]["key"]
                .as_str()
                .unwrap()
                .to_string(),
        );
    }
    keys.sort();
    assert_eq!(keys, ["1@a", "3@a"]);
    // The bad ones are check failures, the first named with its line.
    let failures = setup.failures_of("prs-behind", 1).await;
    let reason = failures[0]["reason"].as_str().unwrap();
    assert!(reason.starts_with("line 2: not a JSON object"), "{reason}");
    assert!(reason.ends_with("(and 1 more bad line)"), "{reason}");
    assert_eq!(setup.trigger("prs-behind").await["state"], "armed");
}

#[tokio::test]
async fn occurrences_of_a_busy_subject_wait_and_one_launch_consumes_every_pending_key_of_it() {
    let (setup, seconds, hold, files) =
        Setup::armed_command("prs-behind", PRS_BEHIND, |setup, files| {
            setup.write_structured_script(files)
        })
        .await;
    // The Baseline check finds nothing and ends.
    setup.runs(&files, 1).await;
    setup.consumed_count("prs-behind", 0).await;
    let deadline = Instant::now() + Duration::from_secs(15);
    while setup.baseline_pending("prs-behind") {
        assert!(Instant::now() < deadline, "the Baseline check did not end");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Pull request 7 appears: its Workflow starts and waits on `hold`.
    std::fs::write(&files.output, pr_line("7@a", "7", "first")).unwrap();
    advance_clock(&seconds, 1);
    let launched = setup.workflows_of("nightly", 1).await;
    let first = launched[0]["id"].as_i64().unwrap();

    // Two more pushes to it while that Workflow runs: both wait, nothing is
    // consumed for them.
    std::fs::write(
        &files.output,
        format!(
            "{}{}{}",
            pr_line("7@a", "7", "first"),
            pr_line("7@b", "7", "second"),
            pr_line("7@c", "7", "third")
        ),
    )
    .unwrap();
    advance_clock(&seconds, 1);
    let deadline = Instant::now() + Duration::from_secs(15);
    while setup.pending_keys("prs-behind").len() < 2 {
        assert!(
            Instant::now() < deadline,
            "the Occurrences were not deferred"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(setup.pending_keys("prs-behind"), ["7@b", "7@c"]);
    assert_eq!(setup.consumed_count("prs-behind", 1).await, ["7@a"]);
    assert_eq!(setup.workflows_of("nightly", 1).await.len(), 1);

    // The Workflow ends: one Workflow for the Subject, with the values of
    // the most recent push, and both keys consumed.
    std::fs::write(&hold, "").unwrap();
    setup.finished(first).await;
    let launched = setup.workflows_of("nightly", 2).await;
    let second = setup.detail(launched[1]["id"].as_i64().unwrap()).await;
    assert_eq!(second["name"], "rebase 7", "{second:#}");
    assert_eq!(second["inputs"][0]["text"], "third");
    assert_eq!(second["trigger"]["key"], "7@c");
    let consumed = setup.consumed_count("prs-behind", 3).await;
    assert_eq!(consumed, ["7@a", "7@b", "7@c"]);
    assert!(setup.pending_keys("prs-behind").is_empty());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(setup.workflows_of("nightly", 2).await.len(), 2);
}

#[tokio::test]
async fn a_pending_key_found_again_with_new_values_launches_with_them() {
    let (setup, seconds, hold, files) =
        Setup::armed_command("prs-behind", PRS_BEHIND, |setup, files| {
            setup.write_structured_script(files)
        })
        .await;
    setup.runs(&files, 1).await;
    let deadline = Instant::now() + Duration::from_secs(15);
    while setup.baseline_pending("prs-behind") {
        assert!(Instant::now() < deadline, "the Baseline check did not end");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Pull request 7's Workflow starts and waits on `hold`.
    std::fs::write(&files.output, pr_line("7@a", "7", "first")).unwrap();
    advance_clock(&seconds, 1);
    let launched = setup.workflows_of("nightly", 1).await;
    let first = launched[0]["id"].as_i64().unwrap();

    // A new push waits while it runs.
    std::fs::write(
        &files.output,
        format!(
            "{}{}",
            pr_line("7@a", "7", "first"),
            pr_line("7@b", "7", "old")
        ),
    )
    .unwrap();
    advance_clock(&seconds, 1);
    let deadline = Instant::now() + Duration::from_secs(15);
    while setup.pending_keys("prs-behind").is_empty() {
        assert!(Instant::now() < deadline, "the Occurrence was not deferred");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // The next check finds the same key with a new value: it stays pending
    // with that value.
    std::fs::write(
        &files.output,
        format!(
            "{}{}",
            pr_line("7@a", "7", "first"),
            pr_line("7@b", "7", "new")
        ),
    )
    .unwrap();
    advance_clock(&seconds, 1);
    setup.runs(&files, 4).await;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let pending = &setup.trigger("prs-behind").await["pending"];
        if pending[0]["values"]["title"] == "new" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the pending values were not refreshed: {pending:#}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    std::fs::write(&hold, "").unwrap();
    setup.finished(first).await;
    let launched = setup.workflows_of("nightly", 2).await;
    let second = setup.detail(launched[1]["id"].as_i64().unwrap()).await;
    assert_eq!(second["trigger"]["key"], "7@b");
    assert_eq!(second["inputs"][0]["text"], "new");
}

#[tokio::test]
async fn the_trigger_list_says_which_triggers_have_a_baseline_check() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template("nightly", &nightly_template(&setup.release_path("nightly")));
    setup.write_trigger("prs-behind", PRS_BEHIND);
    setup.write_trigger("tests-red", TESTS_RED);
    setup.write_trigger(
        "broken",
        "version: 1\nwhen:\n  command:\n    run: [x]\n    every: 1m\n    mode: structured\ntemplate: nightly\ninputs:\n  stamp: x\n",
    );

    let (status, rows) = setup
        .get(&format!("/api/projects/{}/triggers", setup.project_id))
        .await;

    assert_eq!(status, StatusCode::OK, "{rows}");
    let baseline: Vec<(&str, bool)> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["name"].as_str().unwrap(),
                row["baseline_check"].as_bool().unwrap(),
            )
        })
        .collect();
    // An invalid file asks nothing: its dialog shows the errors only.
    assert_eq!(
        baseline,
        [
            ("broken", false),
            ("prs-behind", true),
            ("tests-red", false)
        ]
    );
    let detail = setup.trigger("prs-behind").await;
    assert_eq!(detail["baseline_check"], true, "{detail:#}");
}

// --- An agent trigger (ticket #402, ADR 0046): `serve` runs one autonomous
// session per check, in the project root; its last Marked reply holds an
// `occurrences` block, one JSON line per Occurrence. The Source is a fake
// whose reply is the content of a file the test writes.

/// The text of a trigger file that launches `nightly` for each pull request
/// the agent finds. `markers` go in the first line of the agent's prompt, for
/// the fake Source, which also reads the file its reply comes from there.
fn agent_trigger(source: &str, markers: &str, reply: &Path, skills: &str) -> String {
    let model = if source == "opencode" {
        "anthropic/fake-model"
    } else {
        "fake-model"
    };
    format!(
        "\
version: 1
description: Rebase the pull requests that are behind their base
when:
  agent:
    every: 1m
    source: {source}
    model: {model}
    effort: low
    permissions: all
    skills: [{skills}]
    values: [title]
    prompt: \"{markers} FAKE_REPLY_FILE={} look for pull requests behind\"
template: nightly
name: \"rebase {{{{subject}}}}\"
inputs:
  stamp: \"{{{{title}}}}\"
",
        reply.display()
    )
}

/// A reply that lists `lines` (see [`pr_line`]) in an `occurrences` block.
fn found(lines: &str) -> String {
    format!("These are behind their base.\n\n```occurrences\n{lines}```\n")
}

impl Setup {
    /// A clocked repository with the template `nightly` and the agent trigger
    /// `rebase-my-prs`, armed in the project's root. Returns the file the
    /// fake Source replies with, which `prepare` may fill before the Arming.
    async fn armed_agent(
        markers: &str,
        include_current: bool,
        prepare: impl FnOnce(&Path),
    ) -> (Setup, Arc<AtomicI64>, PathBuf, PathBuf) {
        Setup::armed_agent_on("claude-code", markers, include_current, prepare).await
    }

    /// As [`Setup::armed_agent`], the agent running on `source`.
    async fn armed_agent_on(
        source: &str,
        markers: &str,
        include_current: bool,
        prepare: impl FnOnce(&Path),
    ) -> (Setup, Arc<AtomicI64>, PathBuf, PathBuf) {
        let (clock, seconds) = manual_clock(chrono::Utc::now());
        let setup = Setup::faked_at(clock).await;
        setup.git_init_with_origin();
        let hold = setup.release_path("nightly");
        setup.write_template("nightly", &nightly_template(&hold));
        let reply = setup.repo.parent().unwrap().join("agent-reply");
        std::fs::write(&reply, found("")).unwrap();
        prepare(&reply);
        let markers = markers.replace("{dir}", &reply.parent().unwrap().display().to_string());
        setup.write_trigger(
            "rebase-my-prs",
            &agent_trigger(source, &markers, &reply, ""),
        );
        let root = setup.repo.display().to_string();
        setup
            .arm(
                "rebase-my-prs",
                json!({ "cwd": root, "include_current": include_current }),
            )
            .await;
        (setup, seconds, hold, reply)
    }

    /// How many sessions the agent started, once there are `count` (15
    /// seconds at most).
    async fn agent_runs(&self, count: usize) -> usize {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let runs = self.pwd_of_starts("claude").len();
            if runs >= count {
                return runs;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {count} agent sessions, found {runs}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test]
async fn an_agent_check_consumes_what_it_finds_at_arming_then_launches_a_workflow_per_new_occurrence()
 {
    let (setup, seconds, _hold, reply) = Setup::armed_agent("", false, |reply| {
        std::fs::write(
            reply,
            found(&format!(
                "{}{}",
                pr_line("1@a", "1", "one"),
                pr_line("2@a", "2", "two")
            )),
        )
        .unwrap();
    })
    .await;

    // The Baseline check: a session in the project root, whose Occurrences
    // are consumed and launch nothing.
    setup.agent_runs(1).await;
    assert_eq!(
        setup.consumed_count("rebase-my-prs", 2).await,
        ["1@a", "2@a"]
    );
    assert!(
        setup
            .consumed_keys("rebase-my-prs")
            .iter()
            .all(|key| key.firing_id.is_none())
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    while setup.baseline_pending("rebase-my-prs") {
        assert!(Instant::now() < deadline, "the Baseline check did not end");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        setup.pwd_of_starts("claude"),
        [setup.repo.display().to_string()]
    );
    assert_eq!(setup.workflows().await, json!([]));

    // A new pull request, and the two already consumed given again: one
    // Workflow, for the new one only.
    std::fs::write(
        &reply,
        found(&format!(
            "{}{}{}",
            pr_line("1@a", "1", "one"),
            pr_line("2@a", "2", "two"),
            pr_line("3@a", "3", "three")
        )),
    )
    .unwrap();
    advance_clock(&seconds, 1);
    let launched = setup.workflows_of("nightly", 1).await;
    let detail = setup.detail(launched[0]["id"].as_i64().unwrap()).await;
    assert_eq!(detail["name"], "rebase 3", "{detail:#}");
    assert_eq!(detail["inputs"][0]["text"], "three");
    assert_eq!(detail["trigger"]["key"], "3@a");
    assert_eq!(detail["trigger"]["subject"], "3");
    assert_eq!(setup.consumed_count("rebase-my-prs", 3).await.len(), 3);

    // Found again, it is not launched again.
    advance_clock(&seconds, 1);
    setup.agent_runs(3).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(setup.workflows_of("nightly", 1).await.len(), 1);
    assert_eq!(setup.firings("rebase-my-prs").len(), 1);

    // The keys already seen were never sent to the agent: no prompt of its
    // sessions (the user turns of the files the fake wrote) holds one.
    let sessions = setup
        .repo
        .parent()
        .unwrap()
        .join("home/.claude/projects/-fake-project");
    let mut prompts = 0;
    for file in std::fs::read_dir(sessions).unwrap() {
        let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
        for line in text
            .lines()
            .filter(|line| line.contains("\"type\":\"user\""))
        {
            prompts += 1;
            for key in ["1@a", "2@a", "3@a"] {
                assert!(!line.contains(key), "the prompt holds {key}: {line}");
            }
        }
    }
    assert_eq!(prompts, 3);
}

#[tokio::test]
async fn an_agent_check_runs_each_source_with_the_arguments_of_a_step() {
    for (source, program) in [
        ("claude-code", "claude"),
        ("omp", "omp"),
        ("opencode", "opencode"),
        ("copilot", "copilot"),
    ] {
        let (setup, _seconds, _hold, _reply) = Setup::armed_agent_on(source, "", true, |reply| {
            std::fs::write(reply, found(&pr_line("1@a", "1", "one"))).unwrap();
        })
        .await;

        let launched = setup.workflows_of("nightly", 1).await;

        let detail = setup.detail(launched[0]["id"].as_i64().unwrap()).await;
        assert_eq!(detail["trigger"]["key"], "1@a", "{source}: {detail:#}");
        assert_eq!(
            setup.pwd_of_starts(program)[0],
            setup.repo.display().to_string(),
            "{source}"
        );
    }
}

#[tokio::test]
async fn include_current_makes_the_first_agent_check_launch_what_it_finds() {
    let (setup, _seconds, _hold, _reply) = Setup::armed_agent("", true, |reply| {
        std::fs::write(
            reply,
            found(&format!(
                "{}{}",
                pr_line("1@a", "1", "one"),
                pr_line("2@a", "2", "two")
            )),
        )
        .unwrap();
    })
    .await;

    assert!(!setup.baseline_pending("rebase-my-prs"));
    let launched = setup.workflows_of("nightly", 2).await;
    let mut names = Vec::new();
    for row in &launched {
        names.push(
            setup.detail(row["id"].as_i64().unwrap()).await["name"]
                .as_str()
                .unwrap()
                .to_string(),
        );
    }
    names.sort();
    assert_eq!(names, ["rebase 1", "rebase 2"]);
}

#[tokio::test]
async fn a_check_that_gives_no_occurrences_is_a_failure_each_time_and_the_trigger_stays_armed() {
    // The session ends with a non-zero exit until the file below exists.
    let (setup, seconds, _hold, reply) =
        Setup::armed_agent("FAKE_FAIL_UNTIL={dir}/agent-fine", false, |_| {}).await;
    let fine = reply.parent().unwrap().join("agent-fine");

    // A non-zero exit.
    let failures = setup.failures_of("rebase-my-prs", 1).await;
    assert_eq!(failures[0]["reason"], "exit code 3");
    std::fs::write(&fine, "").unwrap();

    // No block, several blocks.
    std::fs::write(&reply, "Nothing is behind their base.\n").unwrap();
    advance_clock(&seconds, 1);
    let failures = setup.failures_of("rebase-my-prs", 2).await;
    assert_eq!(
        failures[0]["reason"],
        "no ```occurrences block found in the deliverable"
    );
    std::fs::write(&reply, format!("{}{}", found(""), found(""))).unwrap();
    advance_clock(&seconds, 1);
    let failures = setup.failures_of("rebase-my-prs", 3).await;
    assert_eq!(
        failures[0]["reason"],
        "found 2 ```occurrences blocks, expected exactly one"
    );

    // Still armed, the Baseline check still pending, nothing consumed or
    // launched.
    let detail = setup.trigger("rebase-my-prs").await;
    assert_eq!(detail["state"], "armed", "{detail:#}");
    assert!(setup.baseline_pending("rebase-my-prs"));
    assert!(setup.consumed_keys("rebase-my-prs").is_empty());
    assert_eq!(setup.workflows().await, json!([]));

    // A good reply ends the Baseline check.
    std::fs::write(&reply, found(&pr_line("1@a", "1", "one"))).unwrap();
    advance_clock(&seconds, 1);
    assert_eq!(setup.consumed_count("rebase-my-prs", 1).await, ["1@a"]);
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn a_session_with_no_marked_reply_is_a_check_failure() {
    let (setup, _seconds, _hold, _reply) = Setup::armed_agent("FAKE_UNMARKED", false, |_| {}).await;

    let failures = setup.failures_of("rebase-my-prs", 1).await;

    assert_eq!(
        failures[0]["reason"],
        "no deliverable: the session has no reply between `<deliverable>` and `</deliverable>`"
    );
    assert_eq!(setup.trigger("rebase-my-prs").await["state"], "armed");
}

#[tokio::test]
async fn a_bad_line_of_the_block_is_a_check_failure_and_the_good_lines_still_launch() {
    let (setup, _seconds, _hold, _reply) = Setup::armed_agent("", true, |reply| {
        std::fs::write(
            reply,
            found(&format!(
                "{}not json\n{}",
                pr_line("1@a", "1", "one"),
                pr_line("2@a", "2", "two")
            )),
        )
        .unwrap();
    })
    .await;

    assert_eq!(setup.workflows_of("nightly", 2).await.len(), 2);
    let failures = setup.failures_of("rebase-my-prs", 1).await;
    let reason = failures[0]["reason"].as_str().unwrap();
    assert!(reason.starts_with("line 2: not a JSON object"), "{reason}");
}

#[tokio::test]
async fn disarming_kills_the_agent_check_in_progress() {
    let (setup, _seconds, _hold, _reply) = Setup::armed_agent("FAKE_HANG", false, |_| {}).await;
    let pid = setup.hanging(1).await[0];

    let (status, body) = setup
        .send(
            "POST",
            &format!(
                "/api/projects/{}/triggers/rebase-my-prs/disarm",
                setup.project_id
            ),
            None,
        )
        .await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    setup.wait_gone(pid).await;
    assert!(setup.failures_of("rebase-my-prs", 0).await.is_empty());
}

#[tokio::test]
async fn the_skill_of_an_agent_is_part_of_its_arming_and_a_change_of_it_needs_review() {
    let (clock, _seconds) = manual_clock(chrono::Utc::now());
    let setup = Setup::faked_at(clock).await;
    setup.git_init_with_origin();
    setup.write_template("nightly", &nightly_template(&setup.release_path("nightly")));
    setup.write_skill("grilling");
    let reply = setup.repo.parent().unwrap().join("agent-reply");
    std::fs::write(&reply, found("")).unwrap();
    setup.write_trigger(
        "rebase-my-prs",
        &agent_trigger("claude-code", "", &reply, "grilling"),
    );
    let root = setup.repo.display().to_string();

    let armed = setup.arm("rebase-my-prs", json!({ "cwd": root })).await;

    let texts: Vec<(&str, &str)> = armed["texts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|text| {
            (
                text["role"].as_str().unwrap(),
                text["path"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        texts,
        [
            ("trigger", ".encordia/triggers/rebase-my-prs.yaml"),
            ("template", ".encordia/workflows/nightly.yaml"),
            ("skill", ".agents/skills/tdd/SKILL.md"),
            ("skill", ".agents/skills/grilling/SKILL.md"),
        ],
        "{armed:#}"
    );
    assert_eq!(armed["state"], "armed");
    std::fs::write(
        setup.repo.join(".agents/skills/grilling/SKILL.md"),
        "# a change nobody read\n",
    )
    .unwrap();
    assert_eq!(
        setup.trigger("rebase-my-prs").await["state"],
        "needs_review"
    );
}

#[tokio::test]
async fn the_trigger_list_says_an_agent_has_a_baseline_check() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template("nightly", &nightly_template(&setup.release_path("nightly")));
    setup.write_trigger(
        "rebase-my-prs",
        &agent_trigger("opencode", "", Path::new("/tmp/reply"), ""),
    );

    let (status, rows) = setup
        .get(&format!("/api/projects/{}/triggers", setup.project_id))
        .await;

    assert_eq!(status, StatusCode::OK, "{rows}");
    assert_eq!(rows[0]["kind"], "agent", "{rows:#}");
    assert_eq!(rows[0]["state"], "unarmed");
    assert_eq!(rows[0]["baseline_check"], true);
}

// --- Agent checks as sessions outside any Workflow, with their cost (ticket
// #403, ADR 0046).

impl Setup {
    /// The project's only session, once it is archived (15 seconds at most).
    async fn only_session(&self) -> Value {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let (status, detail) = self
                .get(&format!("/api/projects/{}", self.project_id))
                .await;
            assert_eq!(status, StatusCode::OK, "{detail}");
            let sessions = detail["sessions"].as_array().unwrap();
            if sessions.len() == 1 {
                return sessions[0].clone();
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for a session: {detail:#}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[tokio::test]
async fn an_agent_check_session_is_linked_to_its_trigger_and_counted_out_of_workflow() {
    let (setup, _seconds, _hold, _reply) = Setup::armed_agent("", false, |_| {}).await;

    let row = setup.only_session().await;

    let link = json!({ "project_id": setup.project_id, "name": "rebase-my-prs" });
    assert_eq!(row["trigger_check"], link, "{row:#}");
    assert_eq!(row["workflow"], Value::Null);
    assert_eq!(row["launched"], false);
    let session_id = row["session_id"].as_str().unwrap();
    let (status, detail) = setup
        .get(&format!("/api/sessions/claude-code/{session_id}"))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["trigger_check"], link);
    // The Stats count its calls out of workflow, and it makes no Workflow.
    // The session is linked when its check starts but archived when it ends:
    // wait for its calls to reach the Stats.
    let deadline = Instant::now() + Duration::from_secs(15);
    let stats = loop {
        let (_, stats) = setup
            .get(&format!("/api/projects/{}/stats", setup.project_id))
            .await;
        if stats["cost_points"]
            .as_array()
            .is_some_and(|points| !points.is_empty())
        {
            break stats;
        }
        assert!(Instant::now() < deadline, "no cost point: {stats:#}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let points = stats["cost_points"].as_array().unwrap();
    assert!(points.iter().all(|point| point["in_workflow"] == false));
    assert_eq!(stats["templates"], json!([]));
    assert_eq!(setup.workflows().await, json!([]));
    let (status, series) = setup
        .get(&format!(
            "/api/projects/{}/templates/nightly/workflows",
            setup.project_id
        ))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(series, json!([]));
    let (_, home) = setup.get("/api/workflows").await;
    assert_eq!(home, json!([]));
}

#[tokio::test]
async fn the_trigger_page_lists_the_sessions_of_its_agent_checks_and_totals_their_cost() {
    let (setup, seconds, _hold, _reply) = Setup::armed_agent("", false, |_| {}).await;
    setup.agent_runs(1).await;
    advance_clock(&seconds, 1);
    setup.agent_runs(2).await;

    let deadline = Instant::now() + Duration::from_secs(15);
    let detail = loop {
        let detail = setup.trigger("rebase-my-prs").await;
        // A session is linked when its check starts and archived when it ends.
        if detail["check_cost"]["unknown_calls"] == 2 {
            break detail;
        }
        assert!(Instant::now() < deadline, "no two sessions: {detail:#}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    let sessions = detail["check_sessions"].as_array().unwrap();
    for session in sessions {
        assert_eq!(session["source"], "claude-code");
        assert_eq!(session["cost"]["unknown_calls"], 1, "{session:#}");
    }
    assert_ne!(sessions[0]["session_id"], sessions[1]["session_id"]);
    // The model of the fake Source has no price: the total says how many
    // calls are missing from it.
    assert_eq!(
        detail["check_cost"],
        json!({ "kind": "unknown", "usd": null, "unknown_calls": 2 }),
        "{detail:#}"
    );
}

#[tokio::test]
async fn the_page_of_a_trigger_that_is_no_agent_has_no_check_sessions() {
    let setup = Setup::faked().await;
    let (_reply, _hold, _) = setup.armed_spec_to_impl().await;

    let detail = setup.trigger("spec-to-impl").await;

    assert_eq!(detail["check_sessions"], json!([]));
    assert_eq!(detail["check_cost"], Value::Null);
}

// --- The Last check of a command or agent trigger (milestone 10a, spec #407,
// ticket #415, ADR 0047): the manager writes the start and the end of each
// check, dated by its clock, and announces a `trigger-change` after each.

impl Setup {
    fn arming_of(&self, name: &str) -> crate::trigger_store::StoredArming {
        let conn = archive::open_read_only(&self.db_path).unwrap();
        crate::trigger_store::read_arming(&conn, self.project_id, name)
            .unwrap()
            .expect("armed")
    }

    /// The Arming of trigger `name` once `reached` holds for it (15 seconds
    /// at most).
    async fn arming_when(
        &self,
        name: &str,
        what: &str,
        reached: impl Fn(&crate::trigger_store::StoredArming) -> bool,
    ) -> crate::trigger_store::StoredArming {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let arming = self.arming_of(name);
            if reached(&arming) {
                return arming;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {arming:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// The next `trigger-change` of `name` (15 seconds at most).
async fn next_change_of(
    changes: &mut broadcast::Receiver<crate::trigger_store::TriggerChange>,
    name: &str,
) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if changes.recv().await.unwrap().name == name {
                return;
            }
        }
    })
    .await
    .expect("no trigger-change");
}

fn clock_at(seconds: &AtomicI64) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::from_timestamp(seconds.load(Ordering::SeqCst), 0).unwrap()
}

fn found_check(
    at: chrono::DateTime<chrono::Utc>,
    occurrences: u32,
) -> crate::trigger_store::LastCheck {
    crate::trigger_store::LastCheck {
        started_at: at,
        ended_at: at,
        result: encordia_core::trigger::CheckResult::Found { occurrences },
        baseline: false,
        manual: false,
        workflow_id: None,
    }
}

#[tokio::test]
async fn a_command_check_that_finds_nothing_is_the_last_check_at_the_clocks_dates_with_a_trigger_change()
 {
    let (setup, seconds, _hold, files) =
        Setup::armed_command("tests-red", TESTS_RED, |setup, files| {
            setup.write_state_script(files)
        })
        .await;
    let first = clock_at(&seconds);

    // The first check passes: nothing found, at the date the clock gave.
    let arming = setup
        .arming_when("tests-red", "the first check to end", |arming| {
            arming.last_check.is_some()
        })
        .await;
    assert_eq!(arming.last_check, Some(found_check(first, 0)));
    assert_eq!(arming.check_started_at, Some(first));
    assert!(!arming.check_in_progress);

    // The next one announces its start and its end.
    let mut changes = setup.quiet_trigger_changes().await;
    let second = advance_clock(&seconds, 1);
    next_change_of(&mut changes, "tests-red").await;
    next_change_of(&mut changes, "tests-red").await;
    let arming = setup
        .arming_when("tests-red", "the second check to end", |arming| {
            arming.last_check == Some(found_check(second, 0))
        })
        .await;
    assert_eq!(arming.last_check, Some(found_check(second, 0)));
    assert!(!arming.check_in_progress);
    assert_eq!(setup.runs(&files, 2).await, 2);
}

#[tokio::test]
async fn a_check_counts_the_occurrences_it_found_also_when_their_keys_were_already_consumed() {
    let (setup, seconds, _hold, _files) =
        Setup::armed_command("prs-behind", PRS_BEHIND, |setup, files| {
            setup.write_structured_script(files);
            std::fs::write(
                &files.output,
                format!(
                    "{}{}",
                    pr_line("1@a", "1", "one"),
                    pr_line("2@a", "2", "two")
                ),
            )
            .unwrap();
        })
        .await;
    let first = clock_at(&seconds);

    // The Baseline check consumes both: it found 2, and is marked.
    let arming = setup
        .arming_when("prs-behind", "the Baseline check to end", |arming| {
            arming.last_check.is_some()
        })
        .await;
    let mut baseline = found_check(first, 2);
    baseline.baseline = true;
    assert_eq!(arming.last_check, Some(baseline));

    // The same two lines at the next check: already consumed, still found 2.
    let second = advance_clock(&seconds, 1);
    let arming = setup
        .arming_when("prs-behind", "the second check to end", |arming| {
            arming
                .last_check
                .as_ref()
                .is_some_and(|check| check.started_at == second)
        })
        .await;
    assert_eq!(arming.last_check, Some(found_check(second, 2)));
    assert!(setup.firings("prs-behind").is_empty());
}

#[tokio::test]
async fn a_failed_check_is_failed_and_its_reason_stays_in_the_check_failure_only() {
    let (setup, seconds, _hold, files) =
        Setup::armed_command("prs-behind", PRS_BEHIND, |setup, files| {
            setup.write_structured_script(files);
            std::fs::write(&files.state, "4").unwrap();
            std::fs::write(&files.output, pr_line("1@a", "1", "one")).unwrap();
        })
        .await;
    let failed = |at, baseline| crate::trigger_store::LastCheck {
        started_at: at,
        ended_at: at,
        result: encordia_core::trigger::CheckResult::Failed,
        baseline,
        manual: false,
        workflow_id: None,
    };
    let first = clock_at(&seconds);

    // A failed Baseline check is `failed` and `baseline`.
    let arming = setup
        .arming_when("prs-behind", "the failed check to end", |arming| {
            arming.last_check.is_some()
        })
        .await;
    assert_eq!(arming.last_check, Some(failed(first, true)));
    assert_eq!(
        setup.failures_of("prs-behind", 1).await[0]["reason"],
        "exited with code 4: gh: rate limited"
    );

    // The Baseline check works at last, then a later check fails again.
    std::fs::write(&files.state, "0").unwrap();
    let second = advance_clock(&seconds, 1);
    let arming = setup
        .arming_when("prs-behind", "the Baseline check to end", |arming| {
            arming
                .last_check
                .as_ref()
                .is_some_and(|check| check.started_at == second)
        })
        .await;
    let mut baseline = found_check(second, 1);
    baseline.baseline = true;
    assert_eq!(arming.last_check, Some(baseline));
    std::fs::write(&files.state, "4").unwrap();
    let third = advance_clock(&seconds, 1);
    let arming = setup
        .arming_when("prs-behind", "the third check to end", |arming| {
            arming
                .last_check
                .as_ref()
                .is_some_and(|check| check.started_at == third)
        })
        .await;
    assert_eq!(arming.last_check, Some(failed(third, false)));
}

#[tokio::test]
async fn a_check_in_progress_is_set_while_it_runs_and_cleared_by_its_end_each_announced() {
    let mut changes = None;
    let (setup, seconds, _hold, files) =
        Setup::armed_command("tests-red", TESTS_RED, |setup, files| {
            changes = Some(setup.state.trigger_changes.subscribe());
            setup.write_script(
                ".encordia/scripts/check.sh",
                &format!(
                    "echo run >> {}\nwhile [ ! -f {} ]; do sleep 0.05; done\n",
                    files.log.display(),
                    files.release.display()
                ),
            )
        })
        .await;
    let mut changes = changes.unwrap();
    let first = clock_at(&seconds);

    // The Arming announced itself, then the check announces its start.
    next_change_of(&mut changes, "tests-red").await;
    next_change_of(&mut changes, "tests-red").await;
    let arming = setup.arming_of("tests-red");
    assert!(arming.check_in_progress);
    assert_eq!(arming.check_started_at, Some(first));
    assert_eq!(arming.last_check, None);

    // Its end is announced and clears the flag.
    std::fs::write(&files.release, "").unwrap();
    next_change_of(&mut changes, "tests-red").await;
    let arming = setup.arming_of("tests-red");
    assert!(!arming.check_in_progress);
    assert_eq!(arming.last_check, Some(found_check(first, 0)));
}

#[tokio::test]
async fn a_check_killed_by_the_pause_leaves_the_last_check_as_it_was_and_ends_the_check_in_progress()
 {
    // The check ends at once, unless `pids` (here a flag) exists: then it
    // waits for `release`.
    let (setup, seconds, _hold, files) =
        Setup::armed_command("tests-red", TESTS_RED, |setup, files| {
            setup.write_script(
                ".encordia/scripts/check.sh",
                &format!(
                    "echo run >> {}\nwhile [ -f {} ] && [ ! -f {} ]; do sleep 0.05; done\n",
                    files.log.display(),
                    files.pids.display(),
                    files.release.display()
                ),
            )
        })
        .await;
    let first = clock_at(&seconds);
    setup
        .arming_when("tests-red", "the first check to end", |arming| {
            arming.last_check.is_some()
        })
        .await;
    std::fs::write(&files.pids, "").unwrap();
    let second = advance_clock(&seconds, 1);
    setup
        .arming_when("tests-red", "the second check to start", |arming| {
            arming.check_in_progress
        })
        .await;

    setup.pause(true).await;

    let arming = setup
        .arming_when("tests-red", "the killed check to end", |arming| {
            !arming.check_in_progress
        })
        .await;
    assert_eq!(arming.last_check, Some(found_check(first, 0)));
    assert_eq!(arming.check_started_at, Some(second));
}

#[tokio::test]
async fn arming_again_resets_the_last_check() {
    let (setup, seconds, _hold, _files) =
        Setup::armed_command("tests-red", TESTS_RED, |setup, files| {
            setup.write_state_script(files)
        })
        .await;
    let first = clock_at(&seconds);
    let arming = setup
        .arming_when("tests-red", "the first check to end", |arming| {
            arming.last_check.is_some()
        })
        .await;
    assert_eq!(arming.last_check, Some(found_check(first, 0)));
    // Paused, so that no check starts again before the assertions.
    setup.pause(true).await;

    setup
        .arm(
            "tests-red",
            json!({ "cwd": setup.repo.display().to_string() }),
        )
        .await;

    let arming = setup.arming_of("tests-red");
    assert_eq!(arming.last_check, None);
    assert_eq!(arming.check_started_at, None);
    assert!(!arming.check_in_progress);
}

// --- The Last check of a workflow_end trigger (milestone 10a, spec #407,
// ticket #417, ADR 0047): the end of a Workflow of its template that it looked
// at, dated by that Workflow's end.

impl Setup {
    /// When Workflow `id` ended, to the millisecond a check keeps.
    fn ended_at_of(&self, id: i64) -> chrono::DateTime<chrono::Utc> {
        let conn = archive::open_read_only(&self.db_path).unwrap();
        archive::read_workflow(&conn, id)
            .unwrap()
            .and_then(|stored| stored.ended_at)
            .expect("an ended Workflow")
            .trunc_subsecs(3)
    }

    /// The Last check of `name`, once it is `workflow_id`'s (15 seconds at
    /// most).
    async fn last_check_of_workflow(
        &self,
        name: &str,
        workflow_id: i64,
    ) -> crate::trigger_store::LastCheck {
        self.arming_when(name, "the Workflow's end to be checked", |arming| {
            arming
                .last_check
                .as_ref()
                .is_some_and(|check| check.workflow_id == Some(workflow_id))
        })
        .await
        .last_check
        .unwrap()
    }
}

fn workflow_end_check_of(
    ended_at: chrono::DateTime<chrono::Utc>,
    workflow_id: i64,
    occurrences: u32,
) -> crate::trigger_store::LastCheck {
    crate::trigger_store::LastCheck {
        workflow_id: Some(workflow_id),
        ..found_check(ended_at, occurrences)
    }
}

#[tokio::test]
async fn the_end_of_a_workflow_of_its_template_is_the_last_check_with_its_id_and_end_date_and_a_trigger_change()
 {
    // A clock a day ahead: the date of the check is the Workflow's end, not
    // the manager's time.
    let (clock, _seconds) = manual_clock(chrono::Utc::now() + chrono::Duration::days(1));
    let setup = Setup::faked_at(clock).await;
    let (_, hold, _) = setup.armed_spec_to_impl().await;
    assert_eq!(setup.arming_of("spec-to-impl").last_check, None);
    let mut changes = setup.state.trigger_changes.subscribe();

    let ended = setup.run_flow("first spec").await["id"].as_i64().unwrap();

    next_change_of(&mut changes, "spec-to-impl").await;
    let check = setup.last_check_of_workflow("spec-to-impl", ended).await;
    assert_eq!(
        check,
        workflow_end_check_of(setup.ended_at_of(ended), ended, 1)
    );
    // Looked at, it launched: the Firing is not the Last check.
    assert_eq!(setup.firings_of("spec-to-impl", 1).await.len(), 1);
    std::fs::write(&hold, "").unwrap();
}

#[tokio::test]
async fn the_end_of_a_workflow_of_another_template_changes_nothing() {
    let setup = Setup::faked().await;
    let (reply, hold, _) = setup.armed_spec_to_impl().await;
    setup.write_template("other", &spec_template(&reply, None));
    let ours = setup.run_flow("ours").await["id"].as_i64().unwrap();
    let before = setup.last_check_of_workflow("spec-to-impl", ours).await;
    setup.firings_of("spec-to-impl", 1).await;
    let mut changes = setup.quiet_trigger_changes().await;

    let other = setup
        .launch_ok(json!({ "template": "other", "name": "theirs" }))
        .await;
    setup.finished(other).await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    assert_eq!(setup.arming_of("spec-to-impl").last_check, Some(before));
    assert!(changes.try_recv().is_err());
    assert_eq!(setup.firings("spec-to-impl").len(), 1);
    std::fs::write(&hold, "").unwrap();
}

#[tokio::test]
async fn an_end_already_looked_at_or_an_earlier_one_is_not_written_again() {
    let setup = Setup::faked().await;
    let (_, hold, _) = setup.armed_spec_to_impl().await;
    let first = setup.run_flow("first").await["id"].as_i64().unwrap();
    setup.last_check_of_workflow("spec-to-impl", first).await;
    let latest = setup.run_flow("latest").await["id"].as_i64().unwrap();
    let before = setup.last_check_of_workflow("spec-to-impl", latest).await;
    let mut changes = setup.quiet_trigger_changes().await;

    for workflow_id in [latest, first] {
        setup
            .workflows
            .changes
            .send(crate::workflows::WorkflowChange {
                workflow_id,
                project_id: setup.project_id,
            })
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(500)).await;

    assert_eq!(setup.arming_of("spec-to-impl").last_check, Some(before));
    assert!(changes.try_recv().is_err());
    std::fs::write(&hold, "").unwrap();
}

#[tokio::test]
async fn an_end_with_a_status_not_listed_is_a_check_that_found_nothing() {
    let setup = Setup::faked().await;
    let main = setup.git_init_with_origin();
    assert!(!main.is_empty());
    let reply = setup.repo.parent().unwrap().join("reply");
    let hold = setup.release_path("impl");
    let (_, fixed_path) = setup.fail_until("spec");
    std::fs::write(&reply, "issue-42").unwrap();
    setup.write_template("flow", &spec_template(&reply, Some(&fixed_path)));
    setup.write_template("impl", &impl_template(&hold));
    setup.write_trigger("spec-to-impl", SPEC_TO_IMPL);
    setup
        .arm(
            "spec-to-impl",
            json!({ "new_worktree": { "from": "origin/main" } }),
        )
        .await;

    let failed = setup.run_flow("flaky").await;

    assert_eq!(failed["status"], "failed", "{failed:#}");
    let id = failed["id"].as_i64().unwrap();
    let check = setup.last_check_of_workflow("spec-to-impl", id).await;
    assert_eq!(check, workflow_end_check_of(setup.ended_at_of(id), id, 0));
    assert!(setup.firings("spec-to-impl").is_empty());
    assert!(setup.consumed_keys("spec-to-impl").is_empty());
}

#[tokio::test]
async fn an_end_missed_during_the_pause_or_while_the_trigger_needs_review_is_not_a_last_check() {
    let setup = Setup::faked().await;
    let (_, hold, _) = setup.armed_spec_to_impl().await;
    setup.pause(true).await;

    setup.run_flow("during the pause").await;

    setup.missed("spec-to-impl", 1).await;
    assert_eq!(setup.arming_of("spec-to-impl").last_check, None);

    setup.pause(false).await;
    setup.write_trigger(
        "spec-to-impl",
        &format!("{SPEC_TO_IMPL}# a change of mind\n"),
    );
    assert_eq!(setup.trigger("spec-to-impl").await["state"], "needs_review");

    setup.run_flow("while it needs review").await;

    setup.missed("spec-to-impl", 2).await;
    assert_eq!(setup.arming_of("spec-to-impl").last_check, None);
    std::fs::write(&hold, "").unwrap();
}

// --- A Manual check of a command or agent trigger (milestone 10d, spec #449,
// ticket #452): the usual check, asked for by hand.

impl Setup {
    /// Clicks "Check now" once the button is available (15 seconds at most)
    /// and expects `202`.
    async fn click(&self, name: &str) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while self.manual_check_of(name).await["available"] != true {
            assert!(
                Instant::now() < deadline,
                "the button of {name} never became available"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let (status, body) = self.check_now(name).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    }
}

/// `PRS_BEHIND` without `every`.
fn manual_only_prs() -> String {
    let text = PRS_BEHIND.replace("    every: 1m\n", "");
    assert_ne!(text, PRS_BEHIND);
    text
}

#[tokio::test]
async fn a_manual_check_of_a_manual_only_structured_command_launches_one_workflow_per_subject_once()
{
    let (setup, seconds, _hold, files) =
        Setup::armed_command("prs-behind", &manual_only_prs(), |setup, files| {
            setup.write_structured_script(files);
            std::fs::write(
                &files.output,
                format!(
                    "{}{}",
                    pr_line("1@a", "1", "one"),
                    pr_line("2@a", "2", "two")
                ),
            )
            .unwrap();
        })
        .await;
    advance_clock(&seconds, 5);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(std::fs::read_to_string(&files.log).is_err());

    // The first click handles everything that exists.
    setup.click("prs-behind").await;
    setup.runs(&files, 1).await;
    let launched = setup.workflows_of("nightly", 2).await;
    let mut names = Vec::new();
    for row in &launched {
        names.push(
            setup.detail(row["id"].as_i64().unwrap()).await["name"]
                .as_str()
                .unwrap()
                .to_string(),
        );
    }
    names.sort();
    assert_eq!(names, ["rebase 1", "rebase 2"]);
    let firings = setup.firings("prs-behind");
    assert_eq!(firings.len(), 2, "{firings:?}");
    assert!(firings.iter().all(|firing| firing.manual), "{firings:?}");
    let last_check = setup
        .arming_when("prs-behind", "the manual check to end", |arming| {
            arming.last_check.is_some()
        })
        .await
        .last_check
        .unwrap();
    assert!(last_check.manual && !last_check.baseline, "{last_check:?}");

    // The same output again: every key is consumed, nothing launches.
    setup.click("prs-behind").await;
    setup.runs(&files, 2).await;
    setup.click("prs-behind").await;
    setup.runs(&files, 3).await;
    assert_eq!(setup.workflows_of("nightly", 2).await.len(), 2);
    assert_eq!(setup.firings("prs-behind").len(), 2);
    assert_eq!(setup.consumed_keys("prs-behind").len(), 2);
}

#[tokio::test]
async fn a_manual_check_moves_the_base_of_every() {
    let (setup, seconds, _hold, files) =
        Setup::armed_command_with("prs-behind", PRS_BEHIND, true, |setup, files| {
            setup.write_structured_script(files);
        })
        .await;
    setup.runs(&files, 1).await;
    let start = clock_time(&seconds);

    // 30 seconds later the click makes the second check.
    move_clock(&seconds, start + chrono::Duration::seconds(30));
    setup.click("prs-behind").await;
    setup.runs(&files, 2).await;

    // `every` after the first check, but not after the click: nothing.
    move_clock(&seconds, start + chrono::Duration::seconds(70));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(setup.runs(&files, 2).await, 2);

    // `every` after the click: the due check.
    move_clock(&seconds, start + chrono::Duration::seconds(95));
    setup.runs(&files, 3).await;
}

#[tokio::test]
async fn a_manual_check_while_the_baseline_check_is_pending_is_that_baseline_check() {
    let (setup, seconds, _hold, files) =
        Setup::armed_command("prs-behind", PRS_BEHIND, |setup, files| {
            setup.write_structured_script(files);
            std::fs::write(files.state.as_path(), "1").unwrap();
        })
        .await;
    // The due Baseline check failed: it is still pending.
    setup.runs(&files, 1).await;
    setup.failures_of("prs-behind", 1).await;
    assert!(setup.baseline_pending("prs-behind"));

    std::fs::write(&files.state, "0").unwrap();
    std::fs::write(
        &files.output,
        format!(
            "{}{}",
            pr_line("1@a", "1", "one"),
            pr_line("2@a", "2", "two")
        ),
    )
    .unwrap();
    move_clock(
        &seconds,
        clock_time(&seconds) + chrono::Duration::seconds(10),
    );
    setup.click("prs-behind").await;
    setup.runs(&files, 2).await;
    let arming = setup
        .arming_when("prs-behind", "the manual Baseline check to end", |arming| {
            !arming.baseline_pending
                && arming
                    .last_check
                    .as_ref()
                    .is_some_and(|check| check.baseline && check.manual)
        })
        .await;

    let last_check = arming.last_check.unwrap();
    assert!(last_check.baseline && last_check.manual, "{last_check:?}");
    assert_eq!(setup.consumed_count("prs-behind", 2).await, ["1@a", "2@a"]);
    assert_eq!(setup.workflows().await, json!([]));
    assert!(setup.firings("prs-behind").is_empty());
}

#[tokio::test]
async fn a_manual_check_that_fails_is_a_check_failure_and_shows_checking_since_while_it_runs() {
    let (setup, _seconds, _hold, files) =
        Setup::armed_command("prs-behind", &manual_only_prs(), |setup, files| {
            setup.write_script(
                ".encordia/scripts/check.sh",
                &format!(
                    "echo run >> {}\nwhile [ ! -f {} ]; do sleep 0.05; done\necho 'gh: rate limited' >&2\nexit 4\n",
                    files.log.display(),
                    files.release.display()
                ),
            );
        })
        .await;

    setup.click("prs-behind").await;
    setup.runs(&files, 1).await;
    let during = setup.trigger("prs-behind").await;
    assert_ne!(during["checking_since"], Value::Null, "{during:#}");
    assert_eq!(
        during["manual_check"],
        json!({ "available": false, "reason": "checking" })
    );
    let (status, body) = setup.check_now("prs-behind").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    std::fs::write(&files.release, "").unwrap();
    let failures = setup.failures_of("prs-behind", 1).await;
    assert_eq!(
        failures[0]["reason"],
        "exited with code 4: gh: rate limited"
    );
    let after = setup.trigger("prs-behind").await;
    assert_eq!(after["state"], "armed", "{after:#}");
    assert_eq!(setup.workflows().await, json!([]));
}

#[tokio::test]
async fn a_manual_check_cut_by_a_restart_of_serve_leaves_a_manual_only_trigger_available() {
    let (setup, _seconds, _hold, files) =
        Setup::armed_command("prs-behind", &manual_only_prs(), |setup, files| {
            setup.write_script(
                ".encordia/scripts/check.sh",
                &format!(
                    "echo run >> {}\nwhile [ ! -f {} ]; do sleep 0.05; done\n",
                    files.log.display(),
                    files.release.display()
                ),
            );
        })
        .await;
    setup.click("prs-behind").await;
    setup.runs(&files, 1).await;
    assert_eq!(
        setup.manual_check_of("prs-behind").await,
        json!({ "available": false, "reason": "checking" })
    );

    // `serve` stops during the check: no timer checks a manual-only trigger
    // again, so the check in progress ends with the restart.
    let setup = setup.restarted().await;
    std::fs::write(&files.release, "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let row = setup.trigger("prs-behind").await;
        let manual = setup.manual_check_of("prs-behind").await;
        if row["checking_since"] == Value::Null && manual["available"] == json!(true) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the cut check to end: {row:#} {manual:#}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    setup.click("prs-behind").await;
    setup.runs(&files, 2).await;
}

#[tokio::test]
async fn a_manual_check_of_a_command_trigger_is_refused_while_paused_or_needing_review() {
    let (setup, _seconds, _hold, files) =
        Setup::armed_command("prs-behind", &manual_only_prs(), |setup, files| {
            setup.write_structured_script(files);
        })
        .await;

    setup.pause(true).await;
    let (status, body) = setup.check_now("prs-behind").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        setup.manual_check_of("prs-behind").await,
        json!({ "available": false, "reason": "paused" })
    );
    setup.pause(false).await;

    setup.write_trigger(
        "prs-behind",
        &format!("{}# a change nobody read\n", manual_only_prs()),
    );
    let (status, body) = setup.check_now("prs-behind").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        setup.manual_check_of("prs-behind").await,
        json!({ "available": false, "reason": "needs_review" })
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(std::fs::read_to_string(&files.log).is_err());
}

#[tokio::test]
async fn a_manual_only_edge_command_fires_on_the_transition_between_manual_checks() {
    let text = TESTS_RED.replace("    every: 1m\n", "");
    let (setup, _seconds, _hold, files) =
        Setup::armed_command("tests-red", &text, |setup, files| {
            setup.write_state_script(files)
        })
        .await;

    // Green: the first result is not the one it fires on.
    setup.click("tests-red").await;
    setup.runs(&files, 1).await;
    setup.click("tests-red").await;
    setup.runs(&files, 2).await;
    assert_eq!(setup.workflows().await, json!([]));

    // Red: a transition, found by the next click.
    std::fs::write(&files.state, "3").unwrap();
    setup.click("tests-red").await;
    setup.runs(&files, 3).await;
    setup.workflows_of("nightly", 1).await;
    let firings = setup.firings("tests-red");
    assert_eq!(firings.len(), 1, "{firings:?}");
    assert!(firings[0].manual);

    // Still red: no new transition.
    setup.click("tests-red").await;
    setup.runs(&files, 4).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(setup.firings("tests-red").len(), 1);
}

#[tokio::test]
async fn a_firing_made_later_from_a_pending_occurrence_found_by_a_manual_check_stays_manual() {
    let (setup, _seconds, hold, files) =
        Setup::armed_command("prs-behind", &manual_only_prs(), |setup, files| {
            setup.write_structured_script(files);
            std::fs::write(&files.output, pr_line("1@a", "1", "one")).unwrap();
        })
        .await;
    setup.click("prs-behind").await;
    let running = setup.workflows_of("nightly", 1).await[0]["id"]
        .as_i64()
        .unwrap();

    // The same Subject has a new Occurrence while its Workflow runs: deferred.
    std::fs::write(&files.output, pr_line("1@b", "1", "one again")).unwrap();
    setup.runs(&files, 1).await;
    setup.click("prs-behind").await;
    let firings = setup.firings_of("prs-behind", 2).await;
    assert_eq!(
        firings[1].outcome,
        crate::trigger_store::FiringOutcome::Deferred
    );

    // Its Workflow ends: the pending one launches, still "by hand".
    std::fs::write(&hold, "").unwrap();
    setup.finished(running).await;
    let firings = setup.firings_of("prs-behind", 3).await;
    assert_eq!(
        firings[2].outcome,
        crate::trigger_store::FiringOutcome::Launched
    );
    assert!(firings[2].manual, "{firings:?}");
}

#[tokio::test]
async fn a_manual_check_of_a_manual_only_agent_starts_one_session_and_launches_per_subject() {
    let (clock, _seconds) = manual_clock(chrono::Utc::now());
    let setup = Setup::faked_at(clock).await;
    setup.git_init_with_origin();
    let hold = setup.release_path("nightly");
    setup.write_template("nightly", &nightly_template(&hold));
    let reply = setup.repo.parent().unwrap().join("agent-reply");
    std::fs::write(
        &reply,
        found(&format!(
            "{}{}",
            pr_line("1@a", "1", "one"),
            pr_line("2@a", "2", "two")
        )),
    )
    .unwrap();
    let text = agent_trigger("claude-code", "", &reply, "").replace("    every: 1m\n", "");
    setup.write_trigger("rebase-my-prs", &text);
    let root = setup.repo.display().to_string();
    setup.arm("rebase-my-prs", json!({ "cwd": root })).await;
    assert_eq!(
        setup.manual_check_of("rebase-my-prs").await,
        json!({ "available": true, "reason": null })
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(setup.pwd_of_starts("claude").len(), 0);

    setup.click("rebase-my-prs").await;
    setup.agent_runs(1).await;
    setup.workflows_of("nightly", 2).await;
    let firings = setup.firings("rebase-my-prs");
    assert_eq!(firings.len(), 2, "{firings:?}");
    assert!(firings.iter().all(|firing| firing.manual), "{firings:?}");
    assert_eq!(setup.pwd_of_starts("claude").len(), 1);
}

// --- Copilot CLI steps (ticket #537): `copilot --prompt=<prompt> --session-id
// <uuid> ...` on a session id encordia chooses, nothing on stdin.

#[tokio::test]
async fn an_autonomous_copilot_step_runs_to_done_on_the_session_encordia_chose_with_its_prompt_as_an_argument()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let id = setup
        .run(&[
            step_with("build", "copilot", "Build it.", "permissions: all"),
            // The same prompt on a Source that takes it as an argument: what
            // the prompt is, as encordia builds it.
            step_with("twin", "omp", "Build it.", "permissions: all"),
            step_with("review", "omp", "Review it.", "needs: [build]"),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let build = row(&detail, "build");
    assert_eq!(build["status"], "done");
    assert_eq!(build["failure"], Value::Null);
    assert_eq!(build["session"]["source"], "copilot");
    let session = session_id(&detail, "build");
    let text = deliverable(&detail, "build");
    let repo = setup.repo.to_str().unwrap();
    assert!(
        text.starts_with(&format!(
            "args: --session-id {session} --model m-build --reasoning-effort low --no-ask-user --no-color --output-format json --allow-all\ncwd:{repo}\n"
        )),
        "{text}"
    );
    assert_eq!(
        echoed_prompt(&text),
        echoed_prompt(&deliverable(&detail, "twin"))
    );
    assert!(
        deliverable(&detail, "review").contains(&format!("### build\n\n{text}")),
        "the Deliverable is handed on"
    );
    let (_, raw) = setup.get(&format!("/api/workflows/{id}")).await;
    let stats = &row(&raw, "build")["stats"];
    assert_eq!(stats["by_model"][0]["model"], "fake-model", "{stats:#}");
    assert_eq!(setup.diff_of(id, "build").await["state"], "frozen");
}

#[tokio::test]
async fn a_refused_gate_on_a_copilot_step_resumes_its_session_with_the_comment_and_the_same_flags_then_asks_again()
 {
    let setup = Setup::faked().await;
    setup.git_init();
    let id = setup
        .run(&[
            step_with(
                "draft",
                "copilot",
                "Write the draft.",
                "gate: true\npermissions: edits",
            ),
            step_with("after", "omp", "Polish it.", "needs: [draft]"),
        ])
        .await;
    let first = setup.waiting(id, "draft").await;
    let old = deliverable(&first, "draft");
    let session = row(&first, "draft")["session"].clone();
    let session_id = session["session_id"].as_str().unwrap().to_string();
    assert!(
        old.starts_with(&format!(
            "args: --session-id {session_id} --model m-draft --reasoning-effort low --no-ask-user --no-color --output-format json --allow-tool=write\n"
        )),
        "{old}"
    );

    // A comment that looks like a flag, with quotes, is only a comment.
    let comment = "-make the \"title\" shorter and it's short";
    let (status, body) = setup.refuse(id, "draft", comment).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let second = setup
        .wait_for(id, "the reworked deliverable", |detail| {
            let step = row(detail, "draft");
            step["status"] == "waiting"
                && step["deliverable"] != row(&first, "draft")["deliverable"]
        })
        .await;

    assert_eq!(second["status"], "waiting", "{second:#}");
    assert_eq!(row(&second, "after")["status"], "pending");
    let step = row(&second, "draft");
    assert_eq!(step["session"], session, "the same session is resumed");
    assert_eq!(step["failure"], Value::Null);
    assert_eq!(step["earlier_sessions"], json!([]));
    let new = deliverable(&second, "draft");
    assert_ne!(new, old);
    assert!(
        new.starts_with(&format!(
            "args: --resume={session_id} --model m-draft --reasoning-effort low --no-ask-user --no-color --output-format json --allow-tool=write\n"
        )),
        "{new}"
    );
    assert!(new.contains(comment), "{new}");

    let (status, body) = setup.approve(id, "draft").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    let after = deliverable(&detail, "after");
    assert!(after.contains(&format!("### draft\n\n{new}")), "{after}");
    assert!(!after.contains(&old), "{after}");
}

#[tokio::test]
async fn a_prompt_that_starts_with_a_dash_or_holds_quotes_reaches_copilot_as_written() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with(
            "build",
            "copilot",
            "\"--model=x it's \\\"quoted\\\"\"",
            "",
        )])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let text = deliverable(&detail, "build");
    assert!(
        step_part(&text).starts_with("--model=x it's \"quoted\""),
        "{text}"
    );
}

#[tokio::test]
async fn a_copilot_step_that_exits_non_zero_fails_with_its_last_stderr_line_else_with_its_exit_code()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with(
                "with-message",
                "copilot",
                "FAKE_ERROR_LINE=boom FAKE_EXIT_LATE x",
                "",
            ),
            step_with("without-message", "copilot", "FAKE_EXIT_LATE x", ""),
            step_with("exit-zero", "copilot", "FAKE_ERROR_LINE=ignored x", ""),
            step_with("after", "omp", "after", "needs: [with-message]"),
        ])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    assert_eq!(
        row(&detail, "with-message")["failure"],
        "copilot: fake error: boom"
    );
    assert_eq!(row(&detail, "without-message")["failure"], "exit code 3");
    assert_eq!(row(&detail, "exit-zero")["status"], "done");
    assert_eq!(row(&detail, "after")["status"], "pending");
}

#[tokio::test]
async fn retry_of_a_failed_copilot_step_runs_it_again_on_a_new_session_id() {
    let setup = Setup::faked().await;
    let (marker, release) = setup.fail_until("draft");
    let id = setup
        .run(&[step_with(
            "draft",
            "copilot",
            &format!("{marker} FAKE_SLEEP Write."),
            "permissions: edits",
        )])
        .await;
    let failed = setup.finished(id).await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    let first = session_id(&failed, "draft");
    std::fs::write(&release, "").unwrap();

    let (status, body) = setup.retry(id, "draft").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    let second = session_id(&detail, "draft");
    assert_ne!(second, first);
    let text = deliverable(&detail, "draft");
    assert!(
        text.contains(&format!("--session-id {second}")) && text.contains("--allow-tool=write"),
        "{text}"
    );
    assert!(!text.contains("--resume"), "{text}");
    assert_eq!(
        row(&detail, "draft")["earlier_sessions"][0]["session"],
        json!({ "source": "copilot", "session_id": first })
    );
}

/// Why a Copilot CLI unit that ran on the model's default has a warning, for
/// a step `unit` of effort `low` on model `m-<unit>`.
fn copilot_fallback_warning(unit: &str) -> String {
    format!(
        "effort \"low\" is not supported by m-{unit}: ran with the model's default reasoning level"
    )
}

#[tokio::test]
async fn an_effort_copilot_refuses_runs_the_step_once_more_on_the_same_session_without_it_and_warns()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with(
            "build",
            "copilot",
            "Build it. FAKE_NO_EFFORT",
            "permissions: all",
        )])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let step = row(&detail, "build");
    assert_eq!(step["warning"], copilot_fallback_warning("build"));
    assert_eq!(step["failure"], Value::Null);
    assert_eq!(step["earlier_sessions"], json!([]));
    let session = session_id(&detail, "build");
    let text = deliverable(&detail, "build");
    assert!(
        text.starts_with(&format!(
            "args: --session-id {session} --model m-build --no-ask-user --no-color --output-format json --allow-all\n"
        )),
        "{text}"
    );
    let (_, raw) = setup.get(&format!("/api/workflows/{id}")).await;
    let stats = &row(&raw, "build")["stats"];
    assert_eq!(stats["by_model"][0]["llm_calls"], 1, "{stats:#}");
}

#[tokio::test]
async fn a_refused_effort_that_is_refused_again_without_it_is_a_plain_failure() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with(
            "build",
            "copilot",
            "Build it. FAKE_NO_EFFORT FAKE_EXIT_LATE",
            "",
        )])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "failed", "{detail:#}");
    let step = row(&detail, "build");
    assert_eq!(step["failure"], "exit code 3");
    assert_eq!(step["warning"], copilot_fallback_warning("build"));
}

#[tokio::test]
async fn a_refused_gate_that_falls_back_warns_on_the_same_session_then_a_clean_refusal_clears_the_warning()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("draft", "copilot", "Write it.", "gate: true")])
        .await;
    let first = setup.waiting(id, "draft").await;
    let session = session_id(&first, "draft");
    assert_eq!(row(&first, "draft")["warning"], Value::Null);

    let (status, body) = setup.refuse(id, "draft", "FAKE_NO_EFFORT redo").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let fell_back = setup
        .wait_for(id, "the refused gate to wait again", |detail| {
            let step = row(detail, "draft");
            step["status"] == "waiting"
                && step["deliverable"] != row(&first, "draft")["deliverable"]
        })
        .await;
    let step = row(&fell_back, "draft");
    assert_eq!(step["warning"], copilot_fallback_warning("draft"));
    assert_eq!(session_id(&fell_back, "draft"), session);
    assert!(
        deliverable(&fell_back, "draft").contains(&format!("--resume={session}")),
        "{fell_back:#}"
    );
    assert!(
        !deliverable(&fell_back, "draft").contains("--reasoning-effort"),
        "{fell_back:#}"
    );

    let (status, body) = setup.refuse(id, "draft", "tighter please").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let clean = setup
        .wait_for(id, "the second refusal to wait again", |detail| {
            let step = row(detail, "draft");
            step["status"] == "waiting"
                && step["deliverable"] != row(&fell_back, "draft")["deliverable"]
        })
        .await;
    assert_eq!(row(&clean, "draft")["warning"], Value::Null);
    assert!(
        deliverable(&clean, "draft").contains("--reasoning-effort low"),
        "{clean:#}"
    );
}

#[tokio::test]
async fn stop_kills_a_running_copilot_step() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[step_with("hang", "copilot", "do it FAKE_HANG", "")])
        .await;
    let pids = setup.hanging(1).await;

    let (status, body) = setup.stop(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(pids.iter().all(|pid| !is_alive(*pid)), "{pids:?}");
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "stopped");
    assert_eq!(row(&detail, "hang")["status"], "stopped");
}

#[tokio::test]
async fn a_copilot_step_on_a_serve_that_does_not_index_copilot_answers_422_naming_its_steps() {
    let setup = Setup::indexing(&[Source::Omp, Source::ClaudeCode]).await;
    setup.write_template(
        "flow",
        &template_of(&[
            step("spec", ""),
            step_with("build", "copilot", "Build.", "needs: [spec]"),
        ]),
    );

    let (status, text) = setup.launch(json!({})).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert!(text.contains("copilot (steps build)"), "{text}");
    assert_eq!(setup.workflows().await, json!([]));
}

// --- Interactive Copilot CLI steps, Takeover and Reopen terminal (milestone
// 12c, ticket #540): the step Terminal runs `copilot -i` on the session
// encordia chose and follows only that session.

#[tokio::test]
async fn an_interactive_copilot_step_gets_its_prompt_after_i_in_one_argument_and_its_status_follows_the_agent_turn()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with("first", "omp", "Write the spec.", ""),
            tui_step(
                "talk",
                "copilot",
                "\"--model=x it's \\\"quoted\\\"\"",
                "needs: [first]",
            ),
        ])
        .await;

    let detail = setup.waiting_with_terminal(id, "talk").await;

    // Opened with its prompt, the step ran until its agent's Reply ended
    // the Agent turn.
    assert_eq!(setup.states(id, "talk"), &["running", "user"]);
    assert_eq!(row(&detail, "talk")["session"]["source"], "copilot");
    // The fake refuses any argument it does not know: the prompt came after
    // `-i` and was recorded as written.
    let session = session_id(&detail, "talk");
    let replies = setup.replies("copilot", &session, 1).await;
    assert!(
        step_part(replies.last().unwrap()).starts_with("--model=x it's \"quoted\""),
        "{replies:?}"
    );

    // The agent works, then replies: the status follows the Agent turn.
    let terminal = terminal_id(&detail, "talk");
    setup.type_line(&terminal, "work");
    let detail = setup.in_terminal_as(id, "talk", "running").await;
    assert_eq!(row(&detail, "talk")["status"], "running", "{detail:#}");
    setup.type_line(&terminal, "reply done");
    setup.in_terminal_as(id, "talk", "waiting").await;
    assert_eq!(
        setup.states(id, "talk"),
        ["running", "user", "running", "user"]
    );
}

#[tokio::test]
async fn an_interactive_copilot_step_accepts_all_three_permissions_and_passes_their_flags() {
    for (permissions, flag) in [
        ("default", ""),
        ("edits", " --allow-tool=write"),
        ("all", " --allow-all"),
    ] {
        let setup = Setup::faked().await;
        let id = setup
            .run(&[tui_step(
                "talk",
                "copilot",
                "Talk it over.",
                &format!("permissions: {permissions}"),
            )])
            .await;

        let detail = setup.waiting_with_terminal(id, "talk").await;

        let session = session_id(&detail, "talk");
        let replies = setup.replies("copilot", &session, 1).await;
        let expected = format!(
            "<deliverable>\nargs: --session-id {session} --model m-talk --reasoning-effort low{flag}\n"
        );
        assert!(
            replies[0].starts_with(&expected),
            "{permissions}: {replies:?}"
        );
    }
}

#[tokio::test]
async fn reopen_terminal_resumes_the_session_of_a_copilot_step_with_no_prompt() {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[tui_step(
            "talk",
            "copilot",
            "Talk it over.",
            "permissions: edits",
        )])
        .await;
    let first = setup.exit_source(id, "talk", "copilot").await;
    let session = session_id(&setup.detail(id).await, "talk");

    let (status, body) = setup.reopen(id, "talk").await;

    assert_eq!(status, StatusCode::CREATED, "{body}");
    let reopened = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    assert_ne!(reopened, first);
    let detail = setup.running_in(id, "talk", &reopened).await;
    assert_eq!(row(&detail, "talk")["waiting_for"], "user");
    assert_eq!(session_id(&detail, "talk"), session);
    // The exited Terminal the step left behind is closed.
    let (status, _) = setup.get(&format!("/api/terminals/{first}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The fake refuses a resume with a prompt or with print-mode flags.
    setup.type_line(&reopened, "args");
    let replies = setup.replies("copilot", &session, 2).await;
    assert_eq!(
        replies.last().unwrap(),
        &format!(
            "args: --session-id {session} --model m-talk --reasoning-effort low --allow-tool=write"
        )
    );

    // Reopen again while it runs: the same Terminal, nothing started.
    let (status, body) = setup.reopen(id, "talk").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json_of(&body)["terminal_id"], reopened.as_str());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(setup.terminal_count().await, 1);
}

#[tokio::test]
async fn takeover_of_a_failed_autonomous_copilot_step_resumes_its_session_by_hand_and_step_done_ends_it()
 {
    let setup = Setup::faked().await;
    let id = setup
        .run(&[
            step_with(
                "draft",
                "copilot",
                "FAKE_EXIT_LATE Write.",
                "permissions: all",
            ),
            step_with("last", "omp", "Finish.", "needs: [draft]"),
        ])
        .await;
    let failed = setup.finished(id).await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    let draft = row(&failed, "draft");
    assert_eq!(draft["failure"], "exit code 3");
    assert_eq!(draft["can_take_over"], true);
    let session = session_id(&failed, "draft");
    setup.session_archived("copilot", &session).await;

    let (status, body) = setup.takeover(id, "draft").await;

    assert_eq!(status, StatusCode::CREATED, "{body}");
    let terminal = json_of(&body)["terminal_id"].as_str().unwrap().to_string();
    let detail = setup.running_in(id, "draft", &terminal).await;
    assert_eq!(detail["status"], "waiting", "{detail:#}");
    let draft = row(&detail, "draft");
    assert_eq!(draft["waiting_for"], "user");
    assert!(draft["taken_over_at"].is_string());
    assert_eq!(session_id(&detail, "draft"), session);
    // The same session, with no prompt and no print-mode flag.
    setup.type_line(&terminal, "args");
    let replies = setup.replies("copilot", &session, 2).await;
    assert_eq!(
        replies.last().unwrap(),
        &format!("args: --session-id {session} --model m-draft --reasoning-effort low --allow-all")
    );
    let (status, _) = setup.takeover(id, "draft").await;
    assert_eq!(status, StatusCode::CONFLICT);

    // The user finishes by hand: Step done ends the step and starts `last`.
    setup.type_line(&terminal, "reply_marked the finished draft");
    setup.session_file_holds("the finished draft").await;
    let (status, body) = setup.done(id, "draft").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert_eq!(row(&detail, "draft")["deliverable"], "the finished draft");
}

// --- A Conflict resolution on a Copilot CLI item (ticket #541, spec #535,
// ADR 0028): the item's own session is resumed.

#[tokio::test]
async fn a_merge_conflict_of_a_copilot_item_is_resolved_by_resuming_its_own_session() {
    let setup = Setup::faked().await;
    setup.git_init();
    let release = setup.release_path("go");
    let block = items_block(&[
        ("t1", &[], "do t1 FAKE_COMMIT=README:one"),
        (
            "t2",
            &[],
            &format!(
                "do t2 FAKE_WAIT_UNTIL={} FAKE_COMMIT=README:two FAKE_RESOLVE=README:merged",
                release.display()
            ),
        ),
    ]);
    let marker = setup.reply_marker("items", &block);
    let id = setup
        .run(&[
            step_with("tickets", "omp", &format!("do tickets {marker}"), ""),
            step_with(
                "implement",
                "copilot",
                "do implement",
                "for_each: tickets\nparallel: true\npermissions: all",
            ),
        ])
        .await;
    let head = setup.wait_for_conflicting_items_merged_t1(id).await;
    let session = item_session_id(&setup.detail(id).await, "implement", "t2");
    std::fs::write(&release, "").unwrap();

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let t2 = item_row(&detail, "implement", "t2");
    assert_eq!(t2["failure"], Value::Null, "{t2:#}");
    assert_eq!(t2["merge"]["state"], "merged", "{t2:#}");
    assert_eq!(
        t2["conflict_resolution"],
        json!({"state": "resolved", "commit": head, "files": ["README"]}),
        "{t2:#}"
    );
    assert_eq!(item_session_id(&detail, "implement", "t2"), session);
    assert_eq!(t2["earlier_sessions"], json!([]), "{t2:#}");
    assert_eq!(
        std::fs::read_to_string(setup.repo.join("README")).unwrap(),
        "merged\n"
    );
    assert_eq!(setup.states(id, "implement/t2"), ["running", "resolving"]);
}

impl Setup {
    /// Waits until `t1` of workflow `id` is merged and returns the `HEAD`
    /// of the Workflow's directory.
    async fn wait_for_conflicting_items_merged_t1(&self, id: i64) -> String {
        self.wait_for(id, "t1 to be merged", |detail| {
            maybe_item(detail, "implement", "t1")["status"] == "done"
        })
        .await;
        self.git_in(&self.repo, &["rev-parse", "HEAD"])
            .trim()
            .to_string()
    }
}

// --- The Worktree cleanup (milestone 6r, ADR 0061, spec #636, ticket #637):
// a Workflow worktree is removed when its Workflow is `done` or `cancelled`
// and nothing can be lost.

impl Setup {
    /// The recorded Worktree cleanup of the Workflow once there is one.
    async fn cleanup_of(&self, id: i64) -> Value {
        self.wait_for(id, "the worktree cleanup", |detail| {
            !detail["worktree_cleanup"].is_null()
        })
        .await["worktree_cleanup"]
            .clone()
    }
}

#[tokio::test]
async fn a_done_workflow_removes_its_workflow_worktree_and_records_it_keeping_every_branch() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template("flow", &template_of(&[step("only", "")]));
    let branches = setup.git(&["branch", "--format=%(refname:short)"]);

    let (id, dir) = setup.launch_from_ok("origin/main").await;

    assert_eq!(setup.cleanup_of(id).await, "removed");
    assert!(!dir.exists());
    assert_eq!(setup.worktree_paths(), [setup.repo.to_str().unwrap()]);
    assert_eq!(
        setup.git(&["branch", "--format=%(refname:short)"]),
        branches
    );
    let detail = setup.detail(id).await;
    assert_eq!(detail["status"], "done");
    let (_, rows) = setup
        .get(&format!("/api/projects/{}/workflows", setup.project_id))
        .await;
    assert_eq!(rows[0]["worktree_cleanup"], "removed", "{rows:#}");
}

#[tokio::test]
async fn a_done_workflow_keeps_a_worktree_with_an_untracked_file_and_says_why() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    let release = setup.release_path("only");
    setup.write_template(
        "flow",
        &template_of(&[step_with(
            "only",
            "omp",
            &format!("do it {}", hold(&release)),
            "",
        )]),
    );
    let (id, dir) = setup.launch_from_ok("origin/main").await;
    setup
        .wait_for(id, "the step to run", |d| {
            d["steps"][0]["status"] == "running"
        })
        .await;
    std::fs::write(dir.join("scratch.txt"), "work").unwrap();
    std::fs::write(&release, "").unwrap();

    assert_eq!(setup.cleanup_of(id).await, "kept: 1 uncommitted file(s)");
    assert!(dir.is_dir());
    assert_eq!(setup.detail(id).await["status"], "done");
}

#[tokio::test]
async fn a_failed_or_stopped_workflow_keeps_its_worktree_and_records_no_cleanup() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template(
        "flow",
        &template_of(&[step_with("only", "omp", "do it FAKE_EXIT_3", "")]),
    );
    let (failed, failed_dir) = setup.launch_from_ok("origin/main").await;
    assert_eq!(setup.finished(failed).await["status"], "failed");
    let release = setup.release_path("held");
    setup.write_template(
        "flow",
        &template_of(&[step_with(
            "only",
            "omp",
            &format!("do it {}", hold(&release)),
            "",
        )]),
    );
    let (held, held_dir) = setup.launch_from_ok("origin/main").await;
    setup
        .wait_for(held, "the step to run", |d| {
            d["steps"][0]["status"] == "running"
        })
        .await;
    setup.stop(held).await;
    setup.stopped(held).await;

    settle().await;

    for (id, dir) in [(failed, failed_dir), (held, held_dir)] {
        assert!(dir.is_dir());
        assert_eq!(setup.detail(id).await["worktree_cleanup"], Value::Null);
    }
}

#[tokio::test]
async fn cancelling_a_running_workflow_removes_its_worktree_once_its_step_has_stopped() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    let release = setup.release_path("held");
    setup.write_template(
        "flow",
        &template_of(&[step_with(
            "only",
            "omp",
            &format!("do it {}", hold(&release)),
            "",
        )]),
    );
    let (id, dir) = setup.launch_from_ok("origin/main").await;
    setup
        .wait_for(id, "the step to run", |d| {
            d["steps"][0]["status"] == "running"
        })
        .await;

    let (status, body) = setup.cancel(id).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(setup.cleanup_of(id).await, "removed");
    assert!(!dir.exists());
    assert_eq!(setup.detail(id).await["status"], "cancelled");
}

#[tokio::test]
async fn cancelling_a_failed_workflow_removes_its_worktree_and_a_workflow_without_one_records_nothing()
 {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template(
        "flow",
        &template_of(&[step_with("only", "omp", "do it FAKE_EXIT_3", "")]),
    );
    let (failed, dir) = setup.launch_from_ok("origin/main").await;
    assert_eq!(setup.finished(failed).await["status"], "failed");
    let plain = setup.launch_ok(json!({})).await;
    assert_eq!(setup.finished(plain).await["status"], "failed");

    setup.cancel(failed).await;
    setup.cancel(plain).await;

    assert_eq!(setup.cleanup_of(failed).await, "removed");
    assert!(!dir.exists());
    settle().await;
    assert_eq!(setup.detail(plain).await["worktree_cleanup"], Value::Null);
}

#[tokio::test]
async fn step_done_on_the_last_interactive_step_removes_the_worktree_its_terminal_ran_in() {
    let setup = Setup::faked().await;
    setup.git_init_with_origin();
    setup.write_template(
        "flow",
        &template_of(&[tui_step("talk", "omp", "Talk it over.", "")]),
    );
    let (id, dir) = setup.launch_from_ok("origin/main").await;
    let detail = setup.waiting_with_terminal(id, "talk").await;
    let terminal_id = terminal_id(&detail, "talk");
    setup.type_line(&terminal_id, "reply_marked the agreed plan");
    setup.session_file_holds("the agreed plan").await;

    let (status, body) = setup.done(id, "talk").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(setup.cleanup_of(id).await, "removed");
    assert!(!dir.exists());
    assert_eq!(setup.detail(id).await["status"], "done");
}

// --- A Trigger whose template has a Start ref (spec #636, ticket #641): no
// place at the Arming, and a launch refused for its Start ref keeps its key.

#[tokio::test]
async fn a_trigger_of_a_start_ref_template_is_armed_with_no_place_and_retries_a_refused_start_ref()
{
    let (clock, seconds) = manual_clock(chrono::Utc::now());
    let setup = Setup::faked_at(clock).await;
    setup.git_init_with_origin();
    let hold = setup.release_path("nightly");
    setup.write_template(
        "nightly",
        &nightly_template(&hold).replacen(
            "version: 1\n",
            "version: 1\nstart_from: \"origin/{{stamp}}\"\n",
            1,
        ),
    );
    let files = setup.check_files();
    setup.write_structured_script(&files);
    std::fs::write(&files.output, pr_line("7@a", "7", "ghost")).unwrap();
    setup.write_trigger("prs-behind", PRS_BEHIND);

    let armed = setup
        .arm("prs-behind", json!({ "include_current": true }))
        .await;
    assert_eq!(armed["place"], "start_ref", "{armed:#}");
    let conn = archive::open_read_only(&setup.db_path).unwrap();
    let arming = crate::trigger_store::read_arming(&conn, setup.project_id, "prs-behind")
        .unwrap()
        .unwrap();
    assert_eq!(arming.place, crate::trigger_store::ArmedPlace::StartRef);

    // `origin/ghost` does not exist: the launch is refused, its key kept.
    let refused = setup.firings_of("prs-behind", 1).await;
    assert_eq!(
        refused[0].outcome,
        crate::trigger_store::FiringOutcome::Refused
    );
    assert!(
        refused[0]
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("ghost"),
        "{:?}",
        refused[0]
    );
    assert!(refused[0].consumed_keys.is_empty());
    assert!(setup.consumed_keys("prs-behind").is_empty());

    // The branch appears: the next check retries the same key and launches.
    setup.push_branch("ghost");
    advance_clock(&seconds, 1);
    let launched = setup.workflows_of("nightly", 1).await;
    let detail = setup.detail(launched[0]["id"].as_i64().unwrap()).await;
    assert_eq!(detail["trigger"]["key"], "7@a", "{detail:#}");
    assert_eq!(setup.consumed_count("prs-behind", 1).await, ["7@a"]);
    std::fs::write(&hold, "").unwrap();
}

// --- Shared skills (spec #651, ticket #655): the Include commit is frozen
// with the Workflow.

use crate::include_cache::tests::SharedRepo;

impl Setup {
    /// A Shared repository holding the skill `review`, declared by the
    /// project as the Include `shared` (ref `main`).
    fn shared_skill(&self, text: &str) -> SharedRepo {
        let shared = SharedRepo::new();
        shared.commit(".agents/skills/review/SKILL.md", text);
        let dir = self.repo.join(".encordia");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("includes.yaml"),
            format!(
                "version: 1\nincludes:\n  - name: shared\n    repository: {}\n    ref: main\n",
                shared.url()
            ),
        )
        .unwrap();
        shared
    }

    fn frozen_includes(
        &self,
        id: i64,
    ) -> std::collections::BTreeMap<String, archive::FrozenInclude> {
        let conn = archive::open_read_only(&self.db_path).unwrap();
        archive::read_workflow(&conn, id).unwrap().unwrap().includes
    }

    fn extraction_of(&self, shared: &SharedRepo, commit: &str) -> String {
        crate::include_cache::IncludeCache::new(
            self.repo.parent().unwrap().join("includes"),
            Git::new(std::env::var_os("PATH")),
        )
        .extraction(&shared.url(), commit)
        .to_string_lossy()
        .into_owned()
    }
}

#[tokio::test]
async fn a_shared_skill_is_inlined_under_its_absolute_path_and_its_include_commit_is_frozen() {
    let setup = Setup::faked().await;
    let shared = setup.shared_skill("# shared review\n");
    let commit = shared.git(&["rev-parse", "HEAD"]);
    let id = setup
        .run(&[step_with(
            "only",
            "omp",
            "Review it.",
            "skills: [shared/review]",
        )])
        .await;

    let detail = setup.finished(id).await;

    assert_eq!(detail["status"], "done", "{detail:#}");
    let echoed = deliverable(&detail, "only");
    let path = format!(
        "{}/.agents/skills/review/SKILL.md",
        setup.extraction_of(&shared, &commit)
    );
    assert!(
        echoed.contains(&format!("# Skill `{path}`\n\n# shared review\n")),
        "{echoed:?}"
    );
    assert_eq!(
        setup.frozen_includes(id),
        [(
            "shared".to_string(),
            archive::FrozenInclude {
                repository: shared.url(),
                reference: "main".to_string(),
                commit,
                uses: Vec::new(),
            }
        )]
        .into()
    );
}

#[tokio::test]
async fn a_retry_reuses_the_frozen_include_commit_while_a_new_launch_follows_the_branch() {
    let setup = Setup::faked().await;
    let shared = setup.shared_skill("# first review\n");
    let first = shared.git(&["rev-parse", "HEAD"]);
    let (marker, release) = setup.fail_until("only");
    let id = setup
        .run(&[step_with(
            "only",
            "omp",
            &format!("{marker} Review it."),
            "skills: [shared/review]",
        )])
        .await;
    let failed = setup.finished(id).await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    // The branch moves and the Shared repository goes away: a Retry fetches
    // nothing and reads the frozen commit.
    let second = shared.commit(".agents/skills/review/SKILL.md", "# second review\n");
    std::fs::remove_dir_all(shared.dir.path().join(".git")).unwrap();
    std::fs::write(&release, "").unwrap();

    let (status, body) = setup.retry(id, "only").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    let echoed = deliverable(&detail, "only");
    assert!(echoed.contains("# first review"), "{echoed:?}");
    assert!(
        echoed.contains(&setup.extraction_of(&shared, &first)),
        "{echoed:?}"
    );
    assert_eq!(setup.frozen_includes(id)["shared"].commit, first);
    assert_ne!(first, second);
}

#[tokio::test]
async fn a_launch_with_armed_includes_freezes_them_without_resolving_the_ref_or_fetching() {
    let setup = Setup::faked().await;
    let shared = setup.shared_skill("# first review\n");
    let first = shared.git(&["rev-parse", "HEAD"]);
    let steps = [step_with(
        "only",
        "omp",
        "Review it.",
        "skills: [shared/review]",
    )];
    let seen = setup.run(&steps).await;
    setup.finished(seen).await;
    let armed = setup.frozen_includes(seen);
    // The branch moves and the Shared repository goes away: a Trigger's
    // launch fetches nothing and keeps the armed commit.
    shared.commit(".agents/skills/review/SKILL.md", "# second review\n");
    std::fs::remove_dir_all(shared.dir.path().join(".git")).unwrap();
    let mut request = setup.launch_request("flow", setup.at_root());
    request.includes = Some(armed);

    let launched = launch::launch_workflow(&setup.state.launch_context(), request)
        .await
        .unwrap();

    let detail = setup.finished(launched.id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    assert!(deliverable(&detail, "only").contains("# first review"));
    assert_eq!(setup.frozen_includes(launched.id)["shared"].commit, first);
}

#[tokio::test]
async fn a_local_trigger_of_a_template_with_a_shared_skill_launches_at_the_armed_commit_without_fetching()
 {
    let (clock, _seconds) = manual_clock(chrono::Utc::now());
    let setup = Setup::faked_at(clock).await;
    let shared = setup.shared_skill("# first review\n");
    let first = shared.git(&["rev-parse", "HEAD"]);
    let (status, body) = setup
        .send(
            "POST",
            &format!("/api/projects/{}/includes/fetch", setup.project_id),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hold = setup.release_path("nightly");
    setup.write_template(
        "nightly",
        &nightly_template(&hold).replace("skills: [tdd]", "skills: [tdd, shared/review]"),
    );
    setup.write_trigger("every-minute", EVERY_MINUTE);
    setup
        .arm(
            "every-minute",
            json!({ "cwd": setup.repo.to_str().unwrap() }),
        )
        .await;
    // The branch moves and the Shared repository goes away: the Trigger
    // manager must not resolve the ref, which would fetch.
    shared.commit(".agents/skills/review/SKILL.md", "# second review\n");
    std::fs::remove_dir_all(shared.dir.path().join(".git")).unwrap();

    let (status, body) = setup.check_now("every-minute").await;

    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let launched = setup.workflows_of("nightly", 1).await;
    let id = launched[0]["id"].as_i64().unwrap();
    assert_eq!(setup.frozen_includes(id)["shared"].commit, first);
    let firings = setup.firings("every-minute");
    assert_eq!(
        firings[0].outcome,
        crate::trigger_store::FiringOutcome::Launched,
        "{firings:?}"
    );
    std::fs::write(&hold, "").unwrap();
}

#[tokio::test]
async fn a_launch_follows_a_branch_ref_to_its_latest_commit() {
    let setup = Setup::faked().await;
    let shared = setup.shared_skill("# first review\n");
    let steps = [step_with(
        "only",
        "omp",
        "Review it.",
        "skills: [shared/review]",
    )];
    let first = setup.run(&steps).await;
    setup.finished(first).await;
    let second_commit = shared.commit(".agents/skills/review/SKILL.md", "# second review\n");

    let second = setup.run(&steps).await;

    let detail = setup.finished(second).await;
    assert!(deliverable(&detail, "only").contains("# second review"));
    assert_eq!(
        setup.frozen_includes(second)["shared"].commit,
        second_commit
    );
    assert_ne!(setup.frozen_includes(first)["shared"].commit, second_commit);
}

#[tokio::test]
async fn a_launch_whose_include_cannot_be_fetched_answers_409_with_git_s_message_and_creates_nothing()
 {
    let setup = Setup::faked().await;
    let shared = setup.shared_skill("# review\n");
    std::fs::remove_dir_all(shared.dir.path().join(".git")).unwrap();
    setup.write_template(
        "flow",
        &template_of(&[step_with(
            "only",
            "omp",
            "Review it.",
            "skills: [shared/review]",
        )]),
    );

    let (status, text) = setup.launch(json!({})).await;

    assert_eq!(status, StatusCode::CONFLICT, "{text}");
    assert!(text.starts_with("include shared: "), "{text}");
    assert_eq!(setup.workflows().await, json!([]));
}

// --- Included templates (spec #651, ticket #657): the skills are those of the
// Shared repository, at the frozen Include commit.

impl Setup {
    /// A Shared repository holding the template `flow` (one step using the
    /// skill `review`) and that skill, selected by the project's Include
    /// `shared`; the project has no `flow` of its own.
    fn shared_template(&self, skill: &str) -> SharedRepo {
        let shared = SharedRepo::new();
        shared.commit(
            ".encordia/workflows/flow.yaml",
            &template_of(&[step_with("only", "omp", "Review it.", "skills: [review]")]),
        );
        shared.commit(".agents/skills/review/SKILL.md", skill);
        std::fs::write(
            self.repo.join(".encordia/includes.yaml"),
            format!(
                "version: 1\nincludes:\n  - name: shared\n    repository: {}\n    ref: main\n    templates: [flow]\n",
                shared.url()
            ),
        )
        .unwrap();
        shared
    }
}

#[tokio::test]
async fn an_included_template_runs_with_the_skills_of_its_shared_repository_at_the_frozen_commit() {
    let setup = Setup::faked().await;
    std::fs::create_dir_all(setup.repo.join(".encordia")).unwrap();
    let shared = setup.shared_template("# shared review\n");
    let commit = shared.git(&["rev-parse", "HEAD"]);

    let id = setup.launch_ok(json!({})).await;

    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    let path = format!(
        "{}/.agents/skills/review/SKILL.md",
        setup.extraction_of(&shared, &commit)
    );
    assert!(
        deliverable(&detail, "only").contains(&format!("# Skill `{path}`\n\n# shared review\n")),
        "{detail:#}"
    );
    let frozen = &setup.frozen_includes(id)["shared"];
    assert_eq!(frozen.commit, commit);
    assert!(frozen.is_used_as(archive::IncludeUse::Template));
}

#[tokio::test]
async fn the_prompt_of_an_included_template_step_points_at_the_skill_directory_holding_its_script()
{
    let setup = Setup::faked().await;
    std::fs::create_dir_all(setup.repo.join(".encordia")).unwrap();
    let shared = setup.shared_template("# shared review\nRun scripts/check.sh.\n");
    shared.commit(
        ".agents/skills/review/scripts/check.sh",
        "#!/bin/sh\necho checked\n",
    );
    let commit = shared.git(&["rev-parse", "HEAD"]);

    let id = setup.launch_ok(json!({})).await;

    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    let extraction = setup.extraction_of(&shared, &commit);
    // What the faked agent echoes: its arguments, its directory and the
    // prompt between `prompt:` and `end`.
    let echoed = deliverable(&detail, "only");
    let prompt = echoed
        .split_once("prompt:\n")
        .and_then(|(_, rest)| rest.strip_suffix("end"))
        .unwrap_or_else(|| panic!("no prompt in {echoed:?}"));
    insta::assert_snapshot!(prompt.replace(&extraction, "[EXTRACTION]"));
    // The `# Skill` heading is the path of the SKILL.md in the extraction at
    // the frozen commit: the script next to it is readable there.
    let heading = prompt
        .lines()
        .find_map(|line| line.strip_prefix("# Skill `")?.strip_suffix('`'))
        .unwrap();
    let script = Path::new(heading)
        .parent()
        .unwrap()
        .join("scripts/check.sh");
    assert_eq!(
        std::fs::read_to_string(&script).unwrap(),
        "#!/bin/sh\necho checked\n"
    );
    assert!(script.starts_with(&extraction), "{}", script.display());
}

#[tokio::test]
async fn a_retry_of_an_included_template_reuses_the_frozen_commit_and_its_skills() {
    let setup = Setup::faked().await;
    std::fs::create_dir_all(setup.repo.join(".encordia")).unwrap();
    let shared = setup.shared_template("# first review\n");
    let (marker, release) = setup.fail_until("only");
    shared.commit(
        ".encordia/workflows/flow.yaml",
        &template_of(&[step_with(
            "only",
            "omp",
            &format!("{marker} Review it."),
            "skills: [review]",
        )]),
    );
    let first = shared.git(&["rev-parse", "HEAD"]);
    let id = setup.launch_ok(json!({})).await;
    let failed = setup.finished(id).await;
    assert_eq!(failed["status"], "failed", "{failed:#}");
    shared.commit(".agents/skills/review/SKILL.md", "# second review\n");
    std::fs::remove_dir_all(shared.dir.path().join(".git")).unwrap();
    std::fs::write(&release, "").unwrap();

    let (status, body) = setup.retry(id, "only").await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let detail = setup.finished(id).await;
    assert_eq!(detail["status"], "done", "{detail:#}");
    let echoed = deliverable(&detail, "only");
    assert!(echoed.contains("# first review"), "{echoed:?}");
    assert!(
        echoed.contains(&setup.extraction_of(&shared, &first)),
        "{echoed:?}"
    );
}
