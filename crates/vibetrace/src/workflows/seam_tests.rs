//! The Workflow seam (spec #97): the real router over a real writer thread
//! and a temporary Archive, driven through plain HTTP (`oneshot`). The
//! templates and skills of the tests live in a temporary repository
//! declared as a project.

use std::path::PathBuf;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};
use tower::ServiceExt;

use crate::api::{self, AppState};
use crate::terminal::{TerminalConfig, Terminals};
use crate::workflows::Workflows;
use crate::{archive, writer};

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

/// A declared project on a fresh repository, its Archive and its router.
struct Setup {
    _temp: tempfile::TempDir,
    repo: PathBuf,
    project_id: i64,
    router: Router,
    /// Kept alive: an SSE stream ends when its shutdown sender is gone.
    _shutdown: watch::Sender<bool>,
}

impl Setup {
    async fn new() -> Setup {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        // Physical, as declaring resolves symlinks (macOS's temp dir has one).
        let repo = std::fs::canonicalize(temp.path()).unwrap().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();

        let (request_tx, request_rx) = std::sync::mpsc::channel();
        let (events_tx, _events_rx) = std::sync::mpsc::channel();
        writer::spawn(
            archive::open(&db_path).unwrap(),
            Vec::new(),
            Vec::new(),
            request_rx,
            events_tx,
        );
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let router = api::router(AppState {
            db_path: std::sync::Arc::new(db_path),
            prices: None,
            changes: broadcast::channel(16).0,
            shutdown: shutdown_rx,
            writer: request_tx.clone(),
            token: std::sync::Arc::new(TOKEN.to_string()),
            port: PORT,
            terminals: Terminals::start(
                TerminalConfig::new(std::path::Path::new("/nonexistent-home")),
                request_tx.clone(),
            ),
            workflows: Workflows::start(request_tx),
        });

        let mut setup = Setup {
            _temp: temp,
            repo,
            project_id: 0,
            router,
            _shutdown: shutdown_tx,
        };
        let (status, body) = setup
            .send(
                "POST",
                "/api/projects",
                Some(json!({ "path": setup.repo.to_str().unwrap() })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        setup.project_id = json_of(&body)["id"].as_i64().unwrap();
        setup.write_skill("tdd");
        setup
    }

    fn write_template(&self, name: &str, text: &str) {
        let dir = self.repo.join(".vibetrace/workflows");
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

    async fn detail(&self, id: i64) -> Value {
        let (status, body) = self.get(&format!("/api/workflows/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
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
async fn launching_a_template_answers_201_and_the_workflow_reads_back_with_every_step_pending() {
    let setup = Setup::new().await;
    setup.write_template("flow", TWO_STEPS);

    let id = setup.launch_ok(json!({ "name": "  my run  " })).await;

    let detail = setup.detail(id).await;
    assert_eq!(detail["id"], id);
    assert_eq!(detail["name"], "my run");
    assert_eq!(detail["project_id"], setup.project_id);
    assert_eq!(detail["template_name"], "flow");
    assert_eq!(detail["cwd"], setup.repo.to_str().unwrap());
    assert_eq!(detail["status"], "running");
    assert_eq!(detail["stop_reason"], Value::Null);
    assert_eq!(detail["ended_at"], Value::Null);
    let started_at = chrono::DateTime::parse_from_rfc3339(detail["started_at"].as_str().unwrap())
        .unwrap()
        .with_timezone(&chrono::Utc);
    assert!((chrono::Utc::now() - started_at).num_seconds().abs() < 60);

    // The steps: the template API's own `Step`s, in template order, all
    // pending, with nothing started.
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
        assert_eq!(row["status"], "pending");
        for key in [
            "session",
            "deliverable",
            "failure",
            "started_at",
            "ended_at",
        ] {
            assert_eq!(row[key], Value::Null, "{key}");
        }
    }
    assert_eq!(steps[0]["step"]["id"], "spec");
    assert_eq!(steps[1]["step"]["id"], "tickets");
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

#[tokio::test]
async fn a_template_with_an_interactive_or_a_for_each_step_answers_422_naming_them() {
    let setup = Setup::new().await;
    setup.write_template(
        "flow",
        &template_of(&[
            step("spec", ""),
            step("grill", "needs: [spec]").replace("interactive: false", "interactive: true"),
            step("each", "needs: [spec]\nfor_each: spec"),
            step("plain", "needs: [spec]"),
        ]),
    );

    let (status, text) = setup.launch(json!({})).await;

    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert!(text.contains("grill"), "{text}");
    assert!(text.contains("each"), "{text}");
    assert!(!text.contains("plain"), "{text}");
    assert!(!text.contains("spec"), "{text}");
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
    assert_eq!(rows[0]["status"], "running");
    assert_eq!(rows[0]["ended_at"], Value::Null);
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
            "started_at",
            "status",
            "template_name"
        ]
    );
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
    std::fs::remove_file(setup.repo.join(".vibetrace/workflows/flow.yaml")).unwrap();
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
