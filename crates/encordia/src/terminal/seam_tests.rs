//! The Terminal seam (spec #72): the real router served on a
//! `127.0.0.1:0` listener, a `tokio-tungstenite` client driving the
//! WebSocket, and a fake program (`fixtures/terminal/*.sh`, or `/bin/cat`)
//! standing in for the Source. `oneshot` cannot upgrade a WebSocket, hence
//! the real listener; plain HTTP calls still go through `oneshot` on the
//! same router, so both see the same Terminals.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use encordia_core::workflow::{Effort, Permissions, Step, StepSource};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tower::ServiceExt;

use crate::api::{self, AppState};
use crate::terminal::{
    LaunchRequest, ResumeRequest, StepEvent, StepEventKind, StepLaunch, StepLink, StepResume,
    TerminalConfig, Terminals,
};
use crate::{Source, archive, writer};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn fixture_script(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/terminal")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

/// A `serve` on a free port with one declared project (`project_root`),
/// whose Terminals run `omp_program` for oh-my-pi and `claude_program`
/// for Claude Code.
struct Server {
    port: u16,
    db_path: PathBuf,
    project_id: i64,
    project_root: String,
    router: Router,
    /// Flip it to stop the server, as Ctrl-C does.
    shutdown: watch::Sender<bool>,
    /// The task running [`api::serve`]: it ends once the server has
    /// stopped and closed every Terminal.
    serving: tokio::task::JoinHandle<std::io::Result<()>>,
    /// Where the fake Claude Code / oh-my-pi programs' runtime state files
    /// are looked for.
    claude_state_dir: PathBuf,
    omp_state_dir: PathBuf,
    /// The handle the router's state holds, to open Terminals for a
    /// Workflow step (no route does it yet).
    terminals: Terminals,
    /// What the Terminals tell the engine about step Terminals.
    step_events: std::sync::mpsc::Receiver<StepEvent>,
    _temp: tempfile::TempDir,
}

impl Server {
    async fn start(omp_program: &str, claude_program: &str) -> Server {
        Server::start_with_opencode(omp_program, claude_program, "/bin/cat").await
    }

    /// As [`Server::start`], whose Terminals run `opencode_program` for
    /// OpenCode.
    async fn start_with_opencode(
        omp_program: &str,
        claude_program: &str,
        opencode_program: &str,
    ) -> Server {
        Server::start_with_programs(omp_program, claude_program, opencode_program, "/bin/cat").await
    }

    /// As [`Server::start`], whose Terminals run `copilot_program` for
    /// Copilot CLI.
    async fn start_with_copilot(copilot_program: &str) -> Server {
        Server::start_with_programs("/bin/cat", "/bin/cat", "/bin/cat", copilot_program).await
    }

    async fn start_with_programs(
        omp_program: &str,
        claude_program: &str,
        opencode_program: &str,
        copilot_program: &str,
    ) -> Server {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let repo = std::fs::canonicalize(temp.path()).unwrap().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let claude_state_dir = temp.path().join("claude-sessions");
        let omp_state_dir = temp.path().join("omp-terminal-sessions");
        std::fs::create_dir_all(&claude_state_dir).unwrap();
        std::fs::create_dir_all(&omp_state_dir).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (request_tx, request_rx) = std::sync::mpsc::channel();
        let (events_tx, _events_rx) = std::sync::mpsc::channel();
        let (step_events_tx, step_events) = std::sync::mpsc::channel();
        writer::spawn(
            archive::open(&db_path).unwrap(),
            Vec::new(),
            Vec::new(),
            request_rx,
            events_tx,
        );
        let terminals = Terminals::start(
            TerminalConfig {
                claude_program: claude_program.to_string(),
                omp_program: omp_program.to_string(),
                opencode_program: opencode_program.to_string(),
                copilot_program: copilot_program.to_string(),
                claude_state_dir: claude_state_dir.clone(),
                omp_state_dir: omp_state_dir.clone(),
                poll_interval: Duration::from_millis(50),
            },
            request_tx.clone(),
            step_events_tx,
        );
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let subscription_changes = tokio::sync::broadcast::channel(16).0;
        let state = AppState {
            db_path: std::sync::Arc::new(db_path.clone()),
            prices: std::sync::Arc::default(),
            changes: tokio::sync::broadcast::channel(16).0,
            shutdown: shutdown_rx,
            writer: request_tx.clone(),
            token: std::sync::Arc::new(TOKEN.to_string()),
            port,
            terminals: terminals.clone(),
            workflows: crate::workflows::Workflows::start(
                crate::workflows::WorkflowConfig::unavailable(),
                db_path.clone(),
                request_tx,
                terminals.clone(),
                // The engine's own channel: this seam reads `step_events` itself.
                std::sync::mpsc::channel().1,
            ),
            sources: std::sync::Arc::new(crate::selected_sources(None)),
            session_worktree_root: std::sync::Arc::new(std::path::PathBuf::from(
                "/nonexistent/session-worktrees",
            )),
            workflow_worktree_root: std::sync::Arc::new(std::path::PathBuf::from(
                "/nonexistent/workflow-worktrees",
            )),
            subscription_changes: subscription_changes.clone(),
            subscriptions: crate::subscription::Subscriptions::start(
                crate::subscription::SubscriptionConfig::unavailable(),
                &db_path,
                &[],
                subscription_changes,
            ),
            trigger_changes: tokio::sync::broadcast::channel(16).0,
            trigger_manager: crate::triggers::TriggerHandle::default(),
            include_cache_root: std::sync::Arc::new(std::path::PathBuf::from(
                "/nonexistent/includes",
            )),
        };
        let router = api::router(state.clone());
        let serving = tokio::spawn(api::serve(listener, state));

        let mut server = Server {
            port,
            db_path,
            project_id: 0,
            project_root: String::new(),
            router,
            shutdown: shutdown_tx,
            serving,
            claude_state_dir,
            omp_state_dir,
            terminals,
            step_events,
            _temp: temp,
        };
        let (status, body) = server
            .post("/api/projects", json!({ "path": repo.to_str().unwrap() }))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        server.project_id = body["id"].as_i64().unwrap();
        server.project_root = body["root"].as_str().unwrap().to_string();
        server
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", format!("127.0.0.1:{}", self.port))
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
        let body = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        (status, body)
    }

    async fn post(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        self.send("POST", uri, Some(body)).await
    }

    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.send("GET", uri, None).await
    }

    /// Closes a Terminal (`DELETE`): the status answered.
    async fn close(&self, terminal_id: &str) -> StatusCode {
        self.send("DELETE", &format!("/api/terminals/{terminal_id}"), None)
            .await
            .0
    }

    /// The body of a `GET /api/events` stream, subscribed from now on.
    async fn events(&self) -> Body {
        let response = self
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/events")
                    .header("host", format!("127.0.0.1:{}", self.port))
                    .header("authorization", format!("Bearer {TOKEN}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.into_body()
    }

    /// Launches a Terminal in the project root on `source` and returns
    /// its id.
    async fn launch(&self, source: &str, extra: Value) -> String {
        let mut body = json!({
            "project_id": self.project_id,
            "cwd": self.project_root,
            "source": source,
        });
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        let (status, body) = self.post("/api/terminals", body).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["terminal_id"].as_str().unwrap().to_string()
    }

    /// The headers of a page of encordia's own: the token as a cookie
    /// and this server's origin.
    fn own_headers(&self) -> Vec<(&'static str, String)> {
        vec![
            ("cookie", format!("encordia_token={TOKEN}")),
            ("origin", format!("http://127.0.0.1:{}", self.port)),
        ]
    }

    async fn try_connect(
        &self,
        terminal_id: &str,
        headers: &[(&'static str, String)],
    ) -> Result<Ws, tungstenite::Error> {
        let url = format!(
            "ws://127.0.0.1:{}/api/terminals/{terminal_id}/ws",
            self.port
        );
        let mut request = url.into_client_request().unwrap();
        for (name, value) in headers {
            request.headers_mut().insert(*name, value.parse().unwrap());
        }
        tokio_tungstenite::connect_async(request)
            .await
            .map(|(ws, _)| ws)
    }

    async fn connect(&self, terminal_id: &str) -> Ws {
        self.try_connect(terminal_id, &self.own_headers())
            .await
            .expect("the WebSocket upgrade is accepted")
    }
}

/// The HTTP status a refused upgrade answered.
fn refused_with(result: Result<Ws, tungstenite::Error>) -> StatusCode {
    match result {
        Err(tungstenite::Error::Http(response)) => response.status(),
        Err(other) => panic!("expected an HTTP refusal, got {other}"),
        Ok(_) => panic!("expected an HTTP refusal, the upgrade was accepted"),
    }
}

async fn next_message(ws: &mut Ws) -> Message {
    tokio::time::timeout(Duration::from_secs(10), ws.next())
        .await
        .expect("a message arrives within 10 seconds")
        .expect("the WebSocket is still open")
        .expect("the WebSocket read succeeds")
}

/// Reads terminal output (binary messages) until `needle` appeared in it;
/// returns everything read so far.
async fn read_until(ws: &mut Ws, needle: &str) -> String {
    let mut output = String::new();
    while !output.contains(needle) {
        match next_message(ws).await {
            Message::Binary(bytes) => output.push_str(&String::from_utf8_lossy(&bytes)),
            Message::Text(_) | Message::Ping(_) | Message::Pong(_) => {}
            other => {
                panic!("expected output containing {needle:?}, got {other:?} after {output:?}")
            }
        }
    }
    output
}

async fn type_text(ws: &mut Ws, text: &str) {
    ws.send(Message::Binary(text.as_bytes().to_vec().into()))
        .await
        .unwrap();
}

/// The next event of an SSE stream: its name and JSON data.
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

/// Reads until the server closed the WebSocket.
async fn read_until_closed(ws: &mut Ws) {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("the WebSocket is closed within 10 seconds");
        match message {
            None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
            Some(Ok(_)) => {}
        }
    }
}

/// The process id a `pid:<n>` fake program printed.
async fn read_pid(ws: &mut Ws) -> u32 {
    let output = read_until(ws, "pid:").await;
    let mut digits = String::new();
    let mut rest = output.split("pid:").nth(1).unwrap().to_string();
    while !rest.contains(['\r', '\n']) {
        // The number may arrive in the next chunk.
        let Message::Binary(bytes) = next_message(ws).await else {
            continue;
        };
        rest.push_str(&String::from_utf8_lossy(&bytes));
    }
    digits.push_str(rest.split(['\r', '\n']).next().unwrap());
    digits.parse().expect("a process id")
}

fn process_is_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// Waits (at most `within`) until process `pid` is gone.
async fn wait_until_dead(pid: u32, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while process_is_alive(pid) {
        if Instant::now() > deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    true
}

#[tokio::test]
async fn bytes_sent_in_come_back_out_of_the_program() {
    let server = Server::start("/bin/cat", "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut ws = server.connect(&id).await;

    type_text(&mut ws, "ping\n").await;

    read_until(&mut ws, "ping").await;
}

#[tokio::test]
async fn the_program_runs_in_the_launch_directory_with_a_terminal_type_and_image_protocol() {
    let server = Server::start(&fixture_script("env-and-cat.sh"), "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut ws = server.connect(&id).await;

    let output = read_until(&mut ws, &format!("PWD={}", server.project_root)).await;

    assert!(output.contains("TERM=xterm-256color"), "{output:?}");
    // The image protocol the browser's xterm.js draws whatever the format.
    assert!(
        output.contains("PI_FORCE_IMAGE_PROTOCOL=sixel"),
        "{output:?}"
    );
}

#[tokio::test]
async fn the_pwd_a_program_inherits_is_the_directory_it_runs_in() {
    // OpenCode trusts `$PWD` over its real directory: the one `serve` was
    // started in would put its sessions in the wrong project.
    let server = Server::start_with_opencode(
        "/bin/cat",
        "/bin/cat",
        &fixture_script("pwd-env-and-cat.awk"),
    )
    .await;
    let id = server.launch("opencode", json!({})).await;
    let mut ws = server.connect(&id).await;

    read_until(&mut ws, &format!("PWD_ENV={}", server.project_root)).await;
}

#[tokio::test]
async fn a_resize_from_a_view_changes_the_size_the_program_sees() {
    let server = Server::start(&fixture_script("size-on-enter.sh"), "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut ws = server.connect(&id).await;

    ws.send(Message::Text(
        json!({ "type": "resize", "cols": 100, "rows": 30 })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    type_text(&mut ws, "\n").await;

    read_until(&mut ws, "30 100").await;
}

#[tokio::test]
async fn the_program_starts_at_80_by_24() {
    let server = Server::start(&fixture_script("size-on-enter.sh"), "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut ws = server.connect(&id).await;

    type_text(&mut ws, "\n").await;

    read_until(&mut ws, "24 80").await;
}

#[tokio::test]
async fn malformed_and_unknown_control_messages_are_ignored() {
    let server = Server::start("/bin/cat", "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut ws = server.connect(&id).await;

    for text in [
        "not json",
        r#"{"type":"unknown"}"#,
        r#"{"type":"resize","cols":"wide","rows":30}"#,
        r#"{"type":"resize","cols":0,"rows":0}"#,
        r#"{"cols":100,"rows":30}"#,
    ] {
        ws.send(Message::Text(text.into())).await.unwrap();
    }
    type_text(&mut ws, "still-alive\n").await;

    read_until(&mut ws, "still-alive").await;
}

#[tokio::test]
async fn a_second_view_and_a_reconnection_first_receive_the_earlier_output() {
    let server = Server::start(&fixture_script("hello-and-cat.sh"), "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut first = server.connect(&id).await;
    read_until(&mut first, "hello").await;

    let mut second = server.connect(&id).await;
    let Message::Binary(replay) = next_message(&mut second).await else {
        panic!("the replay is the first message");
    };
    assert!(String::from_utf8_lossy(&replay).contains("hello"));

    first.close(None).await.unwrap();
    second.close(None).await.unwrap();
    let mut again = server.connect(&id).await;
    let Message::Binary(replay) = next_message(&mut again).await else {
        panic!("the replay is the first message");
    };
    assert!(String::from_utf8_lossy(&replay).contains("hello"));
}

#[tokio::test]
async fn every_view_receives_the_output_and_may_type() {
    let server = Server::start("/bin/cat", "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut first = server.connect(&id).await;
    let mut second = server.connect(&id).await;

    type_text(&mut second, "from-second\n").await;
    read_until(&mut first, "from-second").await;
    read_until(&mut second, "from-second").await;

    type_text(&mut first, "from-first\n").await;
    read_until(&mut second, "from-first").await;
}

#[tokio::test]
async fn views_are_told_when_the_program_exits_and_the_output_stays_readable() {
    let server = Server::start(&fixture_script("exit-3.sh"), "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut ws = server.connect(&id).await;

    read_until(&mut ws, "bye\r\n").await;
    let Message::Text(control) = next_message(&mut ws).await else {
        panic!("the exit message follows the output");
    };
    let control: Value = serde_json::from_str(control.as_str()).unwrap();
    assert_eq!(control, json!({ "type": "exit", "exit_code": 3 }));

    let mut late = server.connect(&id).await;
    read_until(&mut late, "bye\r\n").await;
    let Message::Text(control) = next_message(&mut late).await else {
        panic!("the exit message follows the replay");
    };
    let control: Value = serde_json::from_str(control.as_str()).unwrap();
    assert_eq!(control, json!({ "type": "exit", "exit_code": 3 }));

    let (status, row) = server.get(&format!("/api/terminals/{id}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(row["state"], "exited");
    assert_eq!(row["exit_code"], 3);
    let (_, all) = server.get("/api/terminals").await;
    assert_eq!(all[0]["id"], id.as_str());
}

#[tokio::test]
async fn a_program_killed_by_a_signal_reports_no_exit_code() {
    let server = Server::start(&fixture_script("kill-self.sh"), "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut ws = server.connect(&id).await;

    read_until(&mut ws, "dying\r\n").await;
    let Message::Text(control) = next_message(&mut ws).await else {
        panic!("the exit message follows the output");
    };
    let control: Value = serde_json::from_str(control.as_str()).unwrap();
    assert_eq!(control, json!({ "type": "exit", "exit_code": null }));

    let (_, row) = server.get(&format!("/api/terminals/{id}")).await;
    assert_eq!(row["state"], "exited");
    assert_eq!(row["exit_code"], Value::Null);
}

#[tokio::test]
async fn closing_a_running_terminal_kills_the_program_closes_its_views_and_removes_it() {
    let server = Server::start(&fixture_script("pid-and-cat.sh"), "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut ws = server.connect(&id).await;
    let pid = read_pid(&mut ws).await;
    assert!(process_is_alive(pid));

    assert_eq!(server.close(&id).await, StatusCode::NO_CONTENT);

    read_until_closed(&mut ws).await;
    let (status, _) = server.get(&format!("/api/terminals/{id}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(wait_until_dead(pid, Duration::from_secs(5)).await);
    // The id is not attachable any more either.
    let result = server.try_connect(&id, &server.own_headers()).await;
    assert_eq!(refused_with(result), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_program_that_ignores_sighup_is_killed_three_seconds_after_close() {
    let server = Server::start(&fixture_script("ignore-hup.sh"), "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut ws = server.connect(&id).await;
    let pid = read_pid(&mut ws).await;

    assert_eq!(server.close(&id).await, StatusCode::NO_CONTENT);

    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(process_is_alive(pid), "SIGHUP alone does not end it");
    assert!(wait_until_dead(pid, Duration::from_secs(4)).await);
}

#[tokio::test]
async fn a_closed_terminal_is_removed_even_after_its_program_exited() {
    let server = Server::start(&fixture_script("exit-3.sh"), "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut ws = server.connect(&id).await;
    read_until(&mut ws, "bye\r\n").await;
    let Message::Text(_) = next_message(&mut ws).await else {
        panic!("the exit message follows the output");
    };

    assert_eq!(server.close(&id).await, StatusCode::NO_CONTENT);

    read_until_closed(&mut ws).await;
    let (status, _) = server.get(&format!("/api/terminals/{id}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn stopping_serve_closes_every_websocket_and_kills_every_program() {
    let server = Server::start(&fixture_script("pid-and-cat.sh"), "/bin/cat").await;
    let first = server.launch("omp", json!({})).await;
    let second = server.launch("omp", json!({})).await;
    let mut first_ws = server.connect(&first).await;
    let mut second_ws = server.connect(&second).await;
    let first_pid = read_pid(&mut first_ws).await;
    let second_pid = read_pid(&mut second_ws).await;

    let started = Instant::now();
    server.shutdown.send(true).unwrap();

    read_until_closed(&mut first_ws).await;
    read_until_closed(&mut second_ws).await;
    tokio::time::timeout(Duration::from_secs(5), server.serving)
        .await
        .expect("serve returns even with WebSockets connected")
        .unwrap()
        .unwrap();
    assert!(wait_until_dead(first_pid, Duration::from_secs(2)).await);
    assert!(wait_until_dead(second_pid, Duration::from_secs(2)).await);
    assert!(started.elapsed() < Duration::from_secs(3), "promptly");
}

#[tokio::test]
async fn stopping_serve_kills_a_program_that_ignores_sighup_before_returning() {
    let server = Server::start(&fixture_script("ignore-hup.sh"), "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut ws = server.connect(&id).await;
    let pid = read_pid(&mut ws).await;

    server.shutdown.send(true).unwrap();

    tokio::time::timeout(Duration::from_secs(8), server.serving)
        .await
        .expect("serve returns")
        .unwrap()
        .unwrap();
    assert!(
        wait_until_dead(pid, Duration::from_secs(2)).await,
        "no program is left behind once serve returned"
    );
}

#[tokio::test]
async fn opening_exiting_and_closing_a_terminal_each_send_a_terminal_change_event() {
    let server = Server::start(&fixture_script("exit-3.sh"), "/bin/cat").await;
    let mut events = server.events().await;

    let id = server.launch("omp", json!({})).await;
    let expected = json!({ "terminal_id": id, "project_id": server.project_id });
    assert_eq!(
        next_event(&mut events).await,
        ("terminal-change".to_string(), expected.clone()),
        "opened"
    );

    assert_eq!(
        next_event(&mut events).await,
        ("terminal-change".to_string(), expected.clone()),
        "exited"
    );
    let (_, row) = server.get(&format!("/api/terminals/{id}")).await;
    assert_eq!(row["state"], "exited");

    assert_eq!(server.close(&id).await, StatusCode::NO_CONTENT);
    assert_eq!(
        next_event(&mut events).await,
        ("terminal-change".to_string(), expected),
        "closed"
    );
}

#[tokio::test]
async fn closing_a_running_terminal_sends_one_event_and_no_exit_event_after_it() {
    let server = Server::start("/bin/cat", "/bin/cat").await;
    let mut events = server.events().await;
    let id = server.launch("omp", json!({})).await;
    let (name, _) = next_event(&mut events).await;
    assert_eq!(name, "terminal-change");

    assert_eq!(server.close(&id).await, StatusCode::NO_CONTENT);
    let (name, payload) = next_event(&mut events).await;
    assert_eq!(name, "terminal-change");
    assert_eq!(payload["terminal_id"], id.as_str());

    // The killed program's exit is nobody's news any more.
    let more = tokio::time::timeout(Duration::from_millis(800), next_event(&mut events)).await;
    assert!(more.is_err(), "unexpected event {more:?}");
}

#[tokio::test]
async fn a_claude_code_launch_passes_its_arguments_separately_and_records_its_session() {
    let server = Server::start("/bin/cat", &fixture_script("args-and-cat.sh")).await;
    let id = server
        .launch(
            "claude-code",
            json!({ "model": "opus[1m]", "name": "fix the $(bug); rm -rf" }),
        )
        .await;
    let mut ws = server.connect(&id).await;

    let output = read_until(&mut ws, "arg:fix the $(bug); rm -rf\r\n").await;

    let conn = Connection::open(&server.db_path).unwrap();
    let (session_id, model, name): (String, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT session_id, requested_model, name FROM launched_sessions WHERE source = 'claude-code'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(model.as_deref(), Some("opus[1m]"));
    assert_eq!(name.as_deref(), Some("fix the $(bug); rm -rf"));
    let expected = format!(
        "arg:--session-id\r\narg:{session_id}\r\narg:--model\r\narg:opus[1m]\r\narg:--name\r\narg:fix the $(bug); rm -rf\r\n"
    );
    assert!(output.contains(&expected), "{output:?}");
}

#[tokio::test]
async fn an_oh_my_pi_launch_records_no_launched_session() {
    let server = Server::start("/bin/cat", "/bin/cat").await;
    server.launch("omp", json!({})).await;

    let conn = Connection::open(&server.db_path).unwrap();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM launched_sessions", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn an_opencode_launch_runs_mini_in_the_directory_and_records_its_session_at_open() {
    let server = Server::start_with_opencode(
        "/bin/cat",
        "/bin/cat",
        &fixture_script("args-dir-and-cat.sh"),
    )
    .await;
    let id = server
        .launch(
            "opencode",
            json!({ "model": "anthropic/claude-sonnet-5-5", "name": "fix the $(bug); rm -rf" }),
        )
        .await;
    let mut ws = server.connect(&id).await;

    let output = read_until(&mut ws, &format!("dir:{}", server.project_root)).await;

    let conn = Connection::open(&server.db_path).unwrap();
    let (session_id, model, name): (String, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT session_id, requested_model, name FROM launched_sessions WHERE source = 'opencode'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(model.as_deref(), Some("anthropic/claude-sonnet-5-5"));
    assert_eq!(name.as_deref(), Some("fix the $(bug); rm -rf"));
    assert!(
        session_id.starts_with("ses_") && session_id.len() == 30,
        "{session_id}"
    );
    // The Session name is encordia's own: `mini` has no flag for it.
    let expected = format!(
        "arg:mini\r\narg:--standalone\r\narg:--session\r\narg:{session_id}\r\narg:--model\r\narg:anthropic/claude-sonnet-5-5\r\ndir:"
    );
    assert!(output.contains(&expected), "{output:?}");

    // No state file: the Terminal's current session is the launch's and
    // never changes, and it has no previous sessions.
    let (_, row) = server.get(&format!("/api/terminals/{id}")).await;
    assert_eq!(row["current_session"], session_id);
    assert_eq!(row["previous_sessions"], json!([]));
    assert_eq!(row["source"], "opencode");
}

#[tokio::test]
async fn an_opencode_launch_without_a_model_passes_no_model() {
    let server = Server::start_with_opencode(
        "/bin/cat",
        "/bin/cat",
        &fixture_script("args-dir-and-cat.sh"),
    )
    .await;
    let id = server.launch("opencode", json!({})).await;
    let mut ws = server.connect(&id).await;

    let output = read_until(&mut ws, "dir:").await;

    assert!(!output.contains("--model"), "{output:?}");
    assert!(!output.contains("arg:-c"), "{output:?}");
}

#[tokio::test]
async fn an_opencode_terminal_that_ignores_sighup_is_killed_three_seconds_after_close() {
    let server =
        Server::start_with_opencode("/bin/cat", "/bin/cat", &fixture_script("ignore-hup.sh")).await;
    let id = server.launch("opencode", json!({})).await;
    let mut ws = server.connect(&id).await;
    let pid = read_pid(&mut ws).await;

    assert_eq!(server.close(&id).await, StatusCode::NO_CONTENT);

    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(process_is_alive(pid), "SIGHUP alone does not end it");
    assert!(wait_until_dead(pid, Duration::from_secs(4)).await);
}

/// Archives a session of the project in the project root, as indexing
/// would have.
fn archive_session(server: &Server, source: &str, session_id: &str) {
    let conn = Connection::open(&server.db_path).unwrap();
    conn.execute(
        "INSERT INTO sessions (source, session_id, cwd) VALUES (?1, ?2, ?3)",
        rusqlite::params![source, session_id, server.project_root],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_projects (source, session_id, project_id, worktree)
         VALUES (?1, ?2, ?3, NULL)",
        rusqlite::params![source, session_id, server.project_id],
    )
    .unwrap();
}

#[tokio::test]
async fn a_resume_runs_each_sources_resume_command_and_records_the_session() {
    let program = fixture_script("args-and-cat.sh");
    let server = Server::start(&program, &program).await;
    archive_session(&server, "claude-code", "claude-sid");
    archive_session(&server, "omp", "omp-sid");

    let (status, body) = server
        .post(
            "/api/terminals",
            json!({
                "resume": { "source": "claude-code", "session_id": "claude-sid" },
                "model": "opus[1m]",
                "name": "back again",
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut ws = server.connect(body["terminal_id"].as_str().unwrap()).await;
    let output = read_until(&mut ws, "arg:back again\r\n").await;
    assert!(
        output.contains("arg:--resume\r\narg:claude-sid\r\narg:--model\r\narg:opus[1m]\r\narg:--name\r\narg:back again\r\n"),
        "{output:?}"
    );

    let (status, body) = server
        .post(
            "/api/terminals",
            json!({
                "resume": { "source": "omp", "session_id": "omp-sid" },
                "model": "opus",
                "name": "not passed to oh-my-pi",
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["terminal_id"].as_str().unwrap().to_string();
    let mut ws = server.connect(&id).await;
    let output = read_until(&mut ws, "arg:opus\r\n").await;
    assert!(
        output.contains("arg:--resume=omp-sid\r\narg:--model\r\narg:opus\r\n"),
        "{output:?}"
    );
    assert!(!output.contains("not passed"), "{output:?}");

    let conn = Connection::open(&server.db_path).unwrap();
    let rows: Vec<(String, String, Option<String>, Option<String>)> = conn
        .prepare(
            "SELECT source, session_id, requested_model, name FROM launched_sessions ORDER BY source",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        [
            (
                "claude-code".to_string(),
                "claude-sid".to_string(),
                Some("opus[1m]".to_string()),
                Some("back again".to_string())
            ),
            (
                "omp".to_string(),
                "omp-sid".to_string(),
                Some("opus".to_string()),
                // The name is stored whichever Source: the UI shows it.
                Some("not passed to oh-my-pi".to_string())
            ),
        ]
    );
}

#[tokio::test]
async fn an_opencode_resume_runs_mini_on_the_sessions_id_in_its_directory_and_records_it() {
    let server = Server::start_with_opencode(
        "/bin/cat",
        "/bin/cat",
        &fixture_script("args-dir-and-cat.sh"),
    )
    .await;
    archive_session(&server, "opencode", "ses_resumed");

    let (status, body) = server
        .post(
            "/api/terminals",
            json!({
                "resume": { "source": "opencode", "session_id": "ses_resumed" },
                "model": "openai/gpt-5-mini",
                "name": "back again",
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["terminal_id"].as_str().unwrap().to_string();
    let mut ws = server.connect(&id).await;
    let output = read_until(&mut ws, &format!("dir:{}", server.project_root)).await;

    // The same session, never `-c` or a fork; the name is encordia's own.
    let expected = "arg:mini\r\narg:--standalone\r\narg:--session\r\narg:ses_resumed\r\narg:--model\r\narg:openai/gpt-5-mini\r\ndir:";
    assert!(output.contains(expected), "{output:?}");
    let conn = Connection::open(&server.db_path).unwrap();
    let row: (String, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT session_id, requested_model, name FROM launched_sessions WHERE source = 'opencode'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        row,
        (
            "ses_resumed".to_string(),
            Some("openai/gpt-5-mini".to_string()),
            Some("back again".to_string())
        )
    );
    // No state file: it keeps its session and never lists previous ones.
    let terminal = server.terminal_row(&id).await;
    assert_eq!(terminal["current_session"], "ses_resumed");
    assert_eq!(terminal["previous_sessions"], json!([]));

    // A second resume of the running session starts nothing.
    let (status, again) = server
        .post(
            "/api/terminals",
            json!({ "resume": { "source": "opencode", "session_id": "ses_resumed" } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["terminal_id"], id.as_str());
    let (_, all) = server.get("/api/terminals").await;
    assert_eq!(all.as_array().unwrap().len(), 1, "{all}");
}

#[tokio::test]
async fn a_copilot_launch_passes_separate_arguments_and_records_its_session_at_open() {
    let server = Server::start_with_copilot(&fixture_script("args-dir-and-cat.sh")).await;
    let id = server
        .launch(
            "copilot",
            json!({ "model": "gpt-5.1", "name": "fix the $(bug); rm -rf" }),
        )
        .await;
    let mut ws = server.connect(&id).await;

    let output = read_until(&mut ws, &format!("dir:{}", server.project_root)).await;

    let conn = Connection::open(&server.db_path).unwrap();
    let (session_id, model, name): (String, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT session_id, requested_model, name FROM launched_sessions WHERE source = 'copilot'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(model.as_deref(), Some("gpt-5.1"));
    assert_eq!(name.as_deref(), Some("fix the $(bug); rm -rf"));
    assert_eq!(session_id.len(), 36, "{session_id}");
    assert_eq!(&session_id[14..15], "4", "a UUID v4: {session_id}");
    let expected = format!(
        "arg:--session-id\r\narg:{session_id}\r\narg:--model\r\narg:gpt-5.1\r\narg:--name\r\narg:fix the $(bug); rm -rf\r\ndir:"
    );
    assert!(output.contains(&expected), "{output:?}");

    // No state file: the Terminal keeps the session it was launched on.
    let row = server.terminal_row(&id).await;
    assert_eq!(row["current_session"], session_id);
    assert_eq!(row["previous_sessions"], json!([]));
    assert_eq!(row["source"], "copilot");
}

#[tokio::test]
async fn a_copilot_resume_runs_on_the_sessions_id_in_its_directory_and_records_it() {
    let server = Server::start_with_copilot(&fixture_script("args-dir-and-cat.sh")).await;
    archive_session(&server, "copilot", "0b9c8a52-1111-4222-8333-444455556666");

    let (status, body) = server
        .post(
            "/api/terminals",
            json!({
                "resume": { "source": "copilot", "session_id": "0b9c8a52-1111-4222-8333-444455556666" },
                "model": "auto",
                "name": "back again",
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["terminal_id"].as_str().unwrap().to_string();
    let mut ws = server.connect(&id).await;
    let output = read_until(&mut ws, &format!("dir:{}", server.project_root)).await;

    // The exact id, never `--resume` or `--continue`; no `--name`.
    let expected = "arg:--session-id\r\narg:0b9c8a52-1111-4222-8333-444455556666\r\narg:--model\r\narg:auto\r\ndir:";
    assert!(output.contains(expected), "{output:?}");
    let conn = Connection::open(&server.db_path).unwrap();
    let row: (String, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT session_id, requested_model, name FROM launched_sessions WHERE source = 'copilot'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        row,
        (
            "0b9c8a52-1111-4222-8333-444455556666".to_string(),
            Some("auto".to_string()),
            Some("back again".to_string())
        )
    );

    // A second resume of the running session starts nothing.
    let (status, again) = server
        .post(
            "/api/terminals",
            json!({ "resume": { "source": "copilot", "session_id": "0b9c8a52-1111-4222-8333-444455556666" } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["terminal_id"], id.as_str());
    let (_, all) = server.get("/api/terminals").await;
    assert_eq!(all.as_array().unwrap().len(), 1, "{all}");
}

#[tokio::test]
async fn the_upgrade_needs_the_token_a_matching_origin_and_host() {
    let server = Server::start("/bin/cat", "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let origin = ("origin", format!("http://127.0.0.1:{}", server.port));
    let cookie = ("cookie", format!("encordia_token={TOKEN}"));

    // No token.
    let result = server.try_connect(&id, std::slice::from_ref(&origin)).await;
    assert_eq!(refused_with(result), StatusCode::UNAUTHORIZED);
    // A wrong token.
    let wrong = ("cookie", format!("encordia_token={}", "f".repeat(64)));
    let result = server.try_connect(&id, &[origin.clone(), wrong]).await;
    assert_eq!(refused_with(result), StatusCode::UNAUTHORIZED);
    // A foreign Origin.
    let foreign = ("origin", "http://evil.example".to_string());
    let result = server.try_connect(&id, &[cookie.clone(), foreign]).await;
    assert_eq!(refused_with(result), StatusCode::FORBIDDEN);
    // No Origin at all: the guard accepts it, the WebSocket route does not.
    let result = server.try_connect(&id, std::slice::from_ref(&cookie)).await;
    assert_eq!(refused_with(result), StatusCode::FORBIDDEN);
    // A foreign Host.
    let host = ("host", "evil.example".to_string());
    let result = server
        .try_connect(&id, &[cookie.clone(), origin.clone(), host])
        .await;
    assert_eq!(refused_with(result), StatusCode::FORBIDDEN);
    // The token as a cookie and the matching Origin: accepted.
    let mut ws = server.try_connect(&id, &[cookie, origin]).await.unwrap();
    type_text(&mut ws, "hi\n").await;
    read_until(&mut ws, "hi").await;
}

#[tokio::test]
async fn the_upgrade_of_an_unknown_terminal_is_a_404() {
    let server = Server::start("/bin/cat", "/bin/cat").await;

    let result = server
        .try_connect("0123456789abcdef0123456789abcdef", &server.own_headers())
        .await;

    assert_eq!(refused_with(result), StatusCode::NOT_FOUND);
}

/// The process id and tty device path a `pid-tty-and-cat.sh` fake program
/// printed.
async fn read_pid_and_tty(ws: &mut Ws) -> (u32, String) {
    let mut output = String::new();
    loop {
        if let Some((_, after_tty)) = output.split_once("tty:/dev/")
            && let Some((tty, _)) = after_tty.split_once(['\r', '\n'])
        {
            let pid = output
                .split_once("pid:")
                .and_then(|(_, rest)| rest.split_once(['\r', '\n']))
                .and_then(|(pid, _)| pid.parse().ok())
                .expect("a process id");
            return (pid, format!("/dev/{tty}"));
        }
        if let Message::Binary(bytes) = next_message(ws).await {
            output.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
}

/// The name of a tty's oh-my-pi state file, spelled out from the spec:
/// the device path without `/dev/`, `/` replaced by `-`.
fn omp_state_name(device: &str) -> String {
    device.strip_prefix("/dev/").unwrap().replace('/', "-")
}

impl Server {
    /// Writes Claude Code's state file for process `pid`.
    fn write_claude_state(&self, pid: u32, session_id: &str) -> PathBuf {
        let path = self.claude_state_dir.join(format!("{pid}.json"));
        std::fs::write(
            &path,
            json!({ "pid": pid, "sessionId": session_id, "cwd": self.project_root, "status": "idle" })
                .to_string(),
        )
        .unwrap();
        path
    }

    /// Writes oh-my-pi's state file for the terminal `device`, naming the
    /// (not necessarily existing) session file of `session_id`.
    fn write_omp_state(&self, device: &str, session_id: &str) -> PathBuf {
        let path = self.omp_state_dir.join(omp_state_name(device));
        std::fs::write(
            &path,
            format!(
                "{root}\n{root}/.omp/sessions/2026-09-30T08-00-00-000Z_{session_id}.jsonl\nextra line\n",
                root = self.project_root
            ),
        )
        .unwrap();
        path
    }

    async fn terminal_row(&self, terminal_id: &str) -> Value {
        let (status, row) = self.get(&format!("/api/terminals/{terminal_id}")).await;
        assert_eq!(status, StatusCode::OK, "{row}");
        row
    }

    /// The `launched_sessions` rows as `(source, session_id, requested_model,
    /// name)`, ordered by session id.
    fn launched_rows(&self) -> Vec<(String, String, Option<String>, Option<String>)> {
        let conn = Connection::open(&self.db_path).unwrap();
        conn.prepare(
            "SELECT source, session_id, requested_model, name FROM launched_sessions ORDER BY session_id",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }
}

/// Waits for a `terminal-change` event of `terminal_id`.
async fn expect_terminal_change(events: &mut Body, terminal_id: &str) {
    assert_eq!(
        next_event(events).await.1["terminal_id"],
        terminal_id,
        "a terminal-change event of the Terminal"
    );
}

/// Asserts that no event arrives for a moment.
async fn expect_no_event(events: &mut Body) {
    let more = tokio::time::timeout(Duration::from_millis(600), next_event(events)).await;
    assert!(more.is_err(), "unexpected event {more:?}");
}

#[tokio::test]
async fn a_claude_code_state_file_moves_the_terminal_to_its_new_session() {
    let server = Server::start("/bin/cat", &fixture_script("pid-and-cat.sh")).await;
    let mut events = server.events().await;
    let id = server
        .launch("claude-code", json!({ "model": "opus", "name": "first" }))
        .await;
    expect_terminal_change(&mut events, &id).await;
    let mut ws = server.connect(&id).await;
    let pid = read_pid(&mut ws).await;
    let first = server.terminal_row(&id).await["current_session"]
        .as_str()
        .unwrap()
        .to_string();

    // A state file naming the session it already runs changes nothing.
    server.write_claude_state(pid, &first);
    expect_no_event(&mut events).await;
    assert_eq!(
        server.terminal_row(&id).await["previous_sessions"],
        json!([])
    );

    // `/clear`: the state file names another session.
    server.write_claude_state(pid, "after-clear");
    expect_terminal_change(&mut events, &id).await;
    let row = server.terminal_row(&id).await;
    assert_eq!(row["current_session"], "after-clear");
    assert_eq!(row["previous_sessions"], json!([first]));

    // Again: most recent first.
    server.write_claude_state(pid, "after-second-clear");
    expect_terminal_change(&mut events, &id).await;
    let row = server.terminal_row(&id).await;
    assert_eq!(row["current_session"], "after-second-clear");
    assert_eq!(row["previous_sessions"], json!(["after-clear", first]));

    // Back to an earlier session: it is not listed twice.
    server.write_claude_state(pid, &first);
    expect_terminal_change(&mut events, &id).await;
    let row = server.terminal_row(&id).await;
    assert_eq!(row["current_session"], first.as_str());
    assert_eq!(
        row["previous_sessions"],
        json!(["after-second-clear", "after-clear"])
    );

    // Every session the Terminal ran is a Launched session; the requested
    // model and name belong to the first one only.
    let mut expected = vec![
        (
            "claude-code".to_string(),
            first.clone(),
            Some("opus".to_string()),
            Some("first".to_string()),
        ),
        (
            "claude-code".to_string(),
            "after-clear".to_string(),
            None,
            None,
        ),
        (
            "claude-code".to_string(),
            "after-second-clear".to_string(),
            None,
            None,
        ),
    ];
    expected.sort_by(|a, b| a.1.cmp(&b.1));
    assert_eq!(server.launched_rows(), expected);
}

#[tokio::test]
async fn an_oh_my_pi_state_file_attaches_the_first_session_with_the_launch_model_and_name() {
    let server = Server::start(&fixture_script("pid-tty-and-cat.sh"), "/bin/cat").await;
    let mut events = server.events().await;
    let id = server
        .launch("omp", json!({ "model": "opus", "name": "my session" }))
        .await;
    expect_terminal_change(&mut events, &id).await;
    let mut ws = server.connect(&id).await;
    let (_, tty) = read_pid_and_tty(&mut ws).await;
    let row = server.terminal_row(&id).await;
    assert_eq!(row["current_session"], Value::Null);
    assert!(server.launched_rows().is_empty());

    server.write_omp_state(&tty, "omp-first");

    expect_terminal_change(&mut events, &id).await;
    let row = server.terminal_row(&id).await;
    assert_eq!(row["current_session"], "omp-first");
    assert_eq!(row["previous_sessions"], json!([]));
    assert_eq!(
        server.launched_rows(),
        [(
            "omp".to_string(),
            "omp-first".to_string(),
            Some("opus".to_string()),
            Some("my session".to_string())
        )]
    );

    // After a clear, the new session carries neither model nor name.
    server.write_omp_state(&tty, "omp-second");
    expect_terminal_change(&mut events, &id).await;
    let row = server.terminal_row(&id).await;
    assert_eq!(row["current_session"], "omp-second");
    assert_eq!(row["previous_sessions"], json!(["omp-first"]));
    assert_eq!(
        server.launched_rows(),
        [
            (
                "omp".to_string(),
                "omp-first".to_string(),
                Some("opus".to_string()),
                Some("my session".to_string())
            ),
            ("omp".to_string(), "omp-second".to_string(), None, None),
        ]
    );
}

#[tokio::test]
async fn a_session_a_terminal_ran_is_launched_once_it_is_indexed() {
    let server = Server::start(&fixture_script("pid-tty-and-cat.sh"), "/bin/cat").await;
    let mut events = server.events().await;
    let id = server.launch("omp", json!({ "name": "named" })).await;
    expect_terminal_change(&mut events, &id).await;
    let mut ws = server.connect(&id).await;
    let (_, tty) = read_pid_and_tty(&mut ws).await;

    server.write_omp_state(&tty, "omp-first");
    expect_terminal_change(&mut events, &id).await;
    archive_session(&server, "omp", "omp-first");

    let (status, list) = server.get("/api/sessions").await;
    assert_eq!(status, StatusCode::OK);
    let row = &list.as_array().unwrap()[0];
    assert_eq!(row["session_id"], "omp-first");
    assert_eq!(row["launched"], true);
    assert_eq!(row["name"], "named");
}

#[tokio::test]
async fn a_state_file_older_than_the_program_is_ignored() {
    let server = Server::start(
        &fixture_script("pid-tty-and-cat.sh"),
        &fixture_script("pid-and-cat.sh"),
    )
    .await;
    let mut events = server.events().await;
    let omp = server.launch("omp", json!({})).await;
    expect_terminal_change(&mut events, &omp).await;
    let claude = server.launch("claude-code", json!({})).await;
    expect_terminal_change(&mut events, &claude).await;
    let mut omp_ws = server.connect(&omp).await;
    let mut claude_ws = server.connect(&claude).await;
    let (_, tty) = read_pid_and_tty(&mut omp_ws).await;
    let claude_pid = read_pid(&mut claude_ws).await;
    let an_hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);

    // Files left by an earlier process with the same pid or tty.
    let omp_file = server.write_omp_state(&tty, "stale-omp");
    std::fs::File::options()
        .write(true)
        .open(&omp_file)
        .unwrap()
        .set_modified(an_hour_ago)
        .unwrap();
    let claude_file = server.write_claude_state(claude_pid, "stale-claude");
    std::fs::File::options()
        .write(true)
        .open(&claude_file)
        .unwrap()
        .set_modified(an_hour_ago)
        .unwrap();

    expect_no_event(&mut events).await;
    let row = server.terminal_row(&omp).await;
    assert_eq!(row["current_session"], Value::Null);
    let previous_claude_session = server.terminal_row(&claude).await;
    assert_ne!(previous_claude_session["current_session"], "stale-claude");
    assert!(
        server
            .launched_rows()
            .iter()
            .all(|(_, session_id, _, _)| !session_id.starts_with("stale-")),
        "{:?}",
        server.launched_rows()
    );

    // The same file, written now, is ours.
    server.write_omp_state(&tty, "fresh-omp");
    expect_terminal_change(&mut events, &omp).await;
    assert_eq!(
        server.terminal_row(&omp).await["current_session"],
        "fresh-omp"
    );
}

#[tokio::test]
async fn unreadable_state_files_leave_the_terminal_without_a_new_session() {
    let server = Server::start(&fixture_script("pid-tty-and-cat.sh"), "/bin/cat").await;
    let mut events = server.events().await;
    let id = server.launch("omp", json!({})).await;
    expect_terminal_change(&mut events, &id).await;
    let mut ws = server.connect(&id).await;
    let (_, tty) = read_pid_and_tty(&mut ws).await;

    for contents in ["", "/work/only-one-line", "/work\n/s/no-underscore.jsonl\n"] {
        std::fs::write(server.omp_state_dir.join(omp_state_name(&tty)), contents).unwrap();
        expect_no_event(&mut events).await;
    }

    assert_eq!(
        server.terminal_row(&id).await["current_session"],
        Value::Null
    );
    assert!(server.launched_rows().is_empty());
}

fn step(source: StepSource, permissions: Permissions) -> Step {
    Step {
        id: "implement".to_string(),
        source,
        model: "some-model".to_string(),
        effort: Effort::Low,
        interactive: true,
        gate: false,
        skills: Vec::new(),
        needs: Vec::new(),
        for_each: None,
        parallel: false,
        input: None,
        prompt: "unused: the prompt is a launch argument".to_string(),
        deliverable: None,
        deliverable_format: None,
        permissions,
        deliverables_from: Vec::new(),
    }
}

fn link() -> StepLink {
    StepLink {
        workflow_id: 7,
        workflow_name: "Add login".to_string(),
        step_id: "implement".to_string(),
        item_id: None,
    }
}

impl Server {
    /// Opens a Terminal for a Workflow step, in the project root.
    async fn launch_step(&self, source: Source, step: Step, prompt: &str) -> String {
        self.terminals
            .launch(LaunchRequest {
                project_id: self.project_id,
                source,
                cwd: PathBuf::from(&self.project_root),
                model: None,
                name: None,
                step: Some(StepLaunch {
                    link: link(),
                    step,
                    prompt: prompt.to_string(),
                    add_dirs: Vec::new(),
                }),
            })
            .await
            .expect("the step Terminal starts")
    }

    /// Resumes the session of a Workflow step in a new Terminal.
    async fn resume_step(&self, source: Source, session_id: &str, step: Step) -> String {
        let resumed = self
            .terminals
            .resume(ResumeRequest {
                project_id: self.project_id,
                source,
                cwd: PathBuf::from(&self.project_root),
                session_id: session_id.to_string(),
                model: None,
                name: None,
                step: Some(StepResume {
                    link: link(),
                    step,
                    add_dirs: Vec::new(),
                }),
            })
            .await
            .expect("the step Terminal starts");
        assert!(!resumed.already_running);
        resumed.terminal_id
    }

    /// The next event the Terminals told the engine; blocks the test
    /// thread only, the Terminals run on their own.
    fn next_step_event(&self) -> StepEvent {
        self.step_events
            .recv_timeout(Duration::from_secs(10))
            .expect("a step event arrives within 10 seconds")
    }

    fn expect_no_step_event(&self) {
        let more = self.step_events.recv_timeout(Duration::from_millis(600));
        assert!(more.is_err(), "unexpected step event {more:?}");
    }
}

fn session_changed(terminal_id: &str, session_id: &str) -> StepEvent {
    StepEvent {
        terminal_id: terminal_id.to_string(),
        link: link(),
        kind: StepEventKind::SessionChanged {
            session_id: session_id.to_string(),
        },
    }
}

#[tokio::test]
async fn a_step_terminal_row_carries_the_step_link_and_any_other_terminal_carries_none() {
    let program = fixture_script("args-and-cat.sh");
    let server = Server::start(&program, &program).await;
    let ordinary = server.launch("omp", json!({})).await;
    let for_step = server
        .launch_step(
            Source::ClaudeCode,
            step(StepSource::ClaudeCode, Permissions::Default),
            "Do it.",
        )
        .await;

    let step_row = server.terminal_row(&for_step).await;
    assert_eq!(
        step_row["workflow"],
        json!({ "id": 7, "name": "Add login", "step_id": "implement", "item_id": null })
    );
    assert_eq!(
        server.terminal_row(&ordinary).await["workflow"],
        Value::Null
    );
    let (_, listed) = server.get("/api/terminals").await;
    let workflows: Vec<&Value> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|row| &row["workflow"])
        .collect();
    assert_eq!(
        workflows,
        [
            &json!({ "id": 7, "name": "Add login", "step_id": "implement", "item_id": null }),
            &Value::Null
        ]
    );
}

#[tokio::test]
async fn a_new_claude_code_step_terminal_runs_the_interactive_command_line_and_records_no_launched_session()
 {
    let server = Server::start("/bin/cat", &fixture_script("args-and-cat.sh")).await;
    let id = server
        .launch_step(
            Source::ClaudeCode,
            step(StepSource::ClaudeCode, Permissions::Edits),
            "--model=other $(rm -rf) 'quoted'",
        )
        .await;
    let mut ws = server.connect(&id).await;

    let output = read_until(&mut ws, " 'quoted'\r\n").await;
    let session_id = server.terminal_row(&id).await["current_session"]
        .as_str()
        .expect("Claude Code's session id is known from the start")
        .to_string();

    let expected = format!(
        "arg:--session-id\r\narg:{session_id}\r\narg:--model\r\narg:some-model\r\narg:--effort\r\narg:low\r\narg:--permission-mode\r\narg:acceptEdits\r\narg:--\r\narg:--model=other $(rm -rf) 'quoted'\r\n"
    );
    assert!(output.contains(&expected), "{output:?}");
    assert!(server.launched_rows().is_empty());
    assert_eq!(
        server.next_step_event(),
        session_changed(&id, &session_id),
        "the session the Terminal starts with"
    );
}

#[tokio::test]
async fn a_new_oh_my_pi_step_terminal_runs_the_interactive_command_line() {
    let server = Server::start(&fixture_script("args-and-cat.sh"), "/bin/cat").await;
    let id = server
        .launch_step(
            Source::Omp,
            step(StepSource::Omp, Permissions::All),
            "-Do it.",
        )
        .await;
    let mut ws = server.connect(&id).await;

    let output = read_until(&mut ws, "arg:-Do it.\r\n").await;

    let expected = "arg:--model\r\narg:some-model\r\narg:--thinking\r\narg:low\r\narg:--approval-mode\r\narg:yolo\r\narg:--\r\narg:-Do it.\r\n";
    assert!(output.contains(expected), "{output:?}");
    // oh-my-pi names its session in its state file only.
    assert_eq!(
        server.terminal_row(&id).await["current_session"],
        Value::Null
    );
    assert!(server.launched_rows().is_empty());
    server.expect_no_step_event();
}

#[tokio::test]
async fn resuming_a_step_terminal_passes_the_resume_flag_and_no_prompt() {
    let program = fixture_script("args-and-cat.sh");
    let server = Server::start(&program, &program).await;

    let claude = server
        .resume_step(
            Source::ClaudeCode,
            "claude-sid",
            step(StepSource::ClaudeCode, Permissions::Default),
        )
        .await;
    let omp = server
        .resume_step(
            Source::Omp,
            "omp-sid",
            step(StepSource::Omp, Permissions::Edits),
        )
        .await;

    let mut ws = server.connect(&claude).await;
    let output = read_until(&mut ws, "arg:low\r\n").await;
    assert_eq!(
        output,
        "arg:--resume\r\narg:claude-sid\r\narg:--model\r\narg:some-model\r\narg:--effort\r\narg:low\r\n"
    );
    let mut ws = server.connect(&omp).await;
    let output = read_until(&mut ws, "arg:write\r\n").await;
    assert_eq!(
        output,
        "arg:--resume=omp-sid\r\narg:--model\r\narg:some-model\r\narg:--thinking\r\narg:low\r\narg:--approval-mode\r\narg:write\r\n"
    );
    for (id, session) in [(&claude, "claude-sid"), (&omp, "omp-sid")] {
        let row = server.terminal_row(id).await;
        assert_eq!(row["current_session"], session);
        assert_eq!(row["workflow"]["step_id"], "implement");
    }
    assert!(server.launched_rows().is_empty());
}

#[tokio::test]
async fn a_step_terminal_tells_the_engine_each_session_it_moves_to_and_records_none_as_launched() {
    let server = Server::start(
        &fixture_script("pid-tty-and-cat.sh"),
        &fixture_script("pid-and-cat.sh"),
    )
    .await;
    let mut events = server.events().await;

    // Claude Code: its own session first, then what `/clear` starts.
    let claude = server
        .launch_step(
            Source::ClaudeCode,
            step(StepSource::ClaudeCode, Permissions::Default),
            "p",
        )
        .await;
    expect_terminal_change(&mut events, &claude).await;
    let first = server.terminal_row(&claude).await["current_session"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(server.next_step_event(), session_changed(&claude, &first));
    let mut ws = server.connect(&claude).await;
    let pid = read_pid(&mut ws).await;
    server.write_claude_state(pid, &first);
    server.expect_no_step_event();
    server.write_claude_state(pid, "after-clear");
    assert_eq!(
        server.next_step_event(),
        session_changed(&claude, "after-clear")
    );
    expect_terminal_change(&mut events, &claude).await;
    let row = server.terminal_row(&claude).await;
    assert_eq!(row["current_session"], "after-clear");
    assert_eq!(row["previous_sessions"], json!([first]));

    // oh-my-pi: the first session its state file names, then another.
    let omp = server
        .launch_step(
            Source::Omp,
            step(StepSource::Omp, Permissions::Default),
            "p",
        )
        .await;
    expect_terminal_change(&mut events, &omp).await;
    let mut ws = server.connect(&omp).await;
    let (_, tty) = read_pid_and_tty(&mut ws).await;
    server.write_omp_state(&tty, "omp-first");
    assert_eq!(server.next_step_event(), session_changed(&omp, "omp-first"));
    server.write_omp_state(&tty, "omp-second");
    assert_eq!(
        server.next_step_event(),
        session_changed(&omp, "omp-second")
    );

    assert!(server.launched_rows().is_empty());
}

#[tokio::test]
async fn a_step_terminal_tells_the_engine_when_its_source_exits() {
    let server = Server::start("/bin/cat", &fixture_script("exit-3.sh")).await;
    let id = server
        .launch_step(
            Source::ClaudeCode,
            step(StepSource::ClaudeCode, Permissions::Default),
            "p",
        )
        .await;

    let event = loop {
        let event = server.next_step_event();
        if !matches!(event.kind, StepEventKind::SessionChanged { .. }) {
            break event;
        }
    };

    assert_eq!(
        event,
        StepEvent {
            terminal_id: id.clone(),
            link: link(),
            kind: StepEventKind::SourceExited { exit_code: Some(3) },
        }
    );
    // The Terminal stays, exited, until it is closed.
    assert_eq!(server.terminal_row(&id).await["state"], "exited");
}

#[tokio::test]
async fn closing_a_step_terminal_tells_the_engine_once_and_closing_another_tells_nothing() {
    let program = fixture_script("args-and-cat.sh");
    let server = Server::start(&program, &program).await;
    let ordinary = server.launch("omp", json!({})).await;
    let id = server
        .launch_step(
            Source::Omp,
            step(StepSource::Omp, Permissions::Default),
            "p",
        )
        .await;

    assert_eq!(server.close(&ordinary).await, StatusCode::NO_CONTENT);
    server.expect_no_step_event();
    assert_eq!(server.close(&id).await, StatusCode::NO_CONTENT);

    assert_eq!(
        server.next_step_event(),
        StepEvent {
            terminal_id: id,
            link: link(),
            kind: StepEventKind::Closed,
        }
    );
    // The killed program's exit is nobody's news any more.
    server.expect_no_step_event();
}

/// OpenCode runs a step's Terminal since milestone 9c: `mini` on a private
/// server, the session encordia chose, the step's model with its effort as
/// the variant and the prompt in one `--prompt=` argument, in the unit's
/// directory. No state file: the Terminal's session never changes, and
/// nothing is recorded as a Launched session.
#[tokio::test]
async fn a_new_opencode_step_terminal_runs_mini_on_its_session_with_the_prompt_in_one_argument() {
    let server = Server::start_with_opencode(
        "/bin/cat",
        "/bin/cat",
        &fixture_script("args-dir-and-cat.sh"),
    )
    .await;
    let id = server
        .launch_step(
            Source::OpenCode,
            step(StepSource::OpenCode, Permissions::Default),
            "--model=other $(rm -rf) 'quoted'",
        )
        .await;
    let mut ws = server.connect(&id).await;

    let output = read_until(&mut ws, &format!("dir:{}", server.project_root)).await;
    let row = server.terminal_row(&id).await;
    let session_id = row["current_session"]
        .as_str()
        .expect("the session id encordia chose is known from the start")
        .to_string();

    assert!(
        session_id.starts_with("ses_") && session_id.len() == 30,
        "{session_id}"
    );
    let expected = format!(
        "arg:mini\r\narg:--standalone\r\narg:--session\r\narg:{session_id}\r\narg:--model\r\narg:some-model#low\r\narg:--prompt=--model=other $(rm -rf) 'quoted'\r\ndir:"
    );
    assert!(output.contains(&expected), "{output:?}");
    assert_eq!(row["source"], "opencode");
    assert_eq!(row["previous_sessions"], json!([]));
    assert_eq!(row["workflow"]["step_id"], "implement");
    assert!(server.launched_rows().is_empty());
    assert_eq!(
        server.next_step_event(),
        session_changed(&id, &session_id),
        "the session the Terminal starts with"
    );
    server.expect_no_step_event();
}

/// A Takeover or a Reopen terminal resumes the step's own session: no
/// prompt, never `--auto`, never a fork, the Terminal's session the one
/// asked for.
#[tokio::test]
async fn resuming_an_opencode_step_terminal_continues_its_session_with_no_prompt() {
    let server = Server::start_with_opencode(
        "/bin/cat",
        "/bin/cat",
        &fixture_script("args-dir-and-cat.sh"),
    )
    .await;

    let id = server
        .resume_step(
            Source::OpenCode,
            "ses_abc",
            step(StepSource::OpenCode, Permissions::Default),
        )
        .await;

    let mut ws = server.connect(&id).await;
    let output = read_until(&mut ws, &format!("dir:{}", server.project_root)).await;
    assert_eq!(
        output,
        format!(
            "arg:mini\r\narg:--standalone\r\narg:--session\r\narg:ses_abc\r\narg:--model\r\narg:some-model#low\r\ndir:{}\r\n",
            server.project_root
        )
    );
    let row = server.terminal_row(&id).await;
    assert_eq!(row["current_session"], "ses_abc");
    assert_eq!(row["workflow"]["step_id"], "implement");
    assert!(server.launched_rows().is_empty());
}

/// Copilot CLI runs a step's Terminal since milestone 12c: `-i <prompt>` in
/// one argument, the session id encordia chose, the step's model and effort
/// and its Permissions flags, in the unit's directory. No state file: the
/// Terminal's session never changes, and nothing is recorded as a Launched
/// session.
#[tokio::test]
async fn a_new_copilot_step_terminal_sends_its_prompt_with_i_on_a_session_encordia_chose() {
    let server = Server::start_with_copilot(&fixture_script("args-dir-and-cat.sh")).await;
    let id = server
        .launch_step(
            Source::Copilot,
            step(StepSource::Copilot, Permissions::Edits),
            "--model=other $(rm -rf) 'quoted'",
        )
        .await;
    let mut ws = server.connect(&id).await;

    let output = read_until(&mut ws, &format!("dir:{}", server.project_root)).await;
    let row = server.terminal_row(&id).await;
    let session_id = row["current_session"]
        .as_str()
        .expect("the session id encordia chose is known from the start")
        .to_string();

    assert_eq!(session_id.len(), 36, "{session_id}");
    let expected = format!(
        "arg:-i\r\narg:--model=other $(rm -rf) 'quoted'\r\narg:--session-id\r\narg:{session_id}\r\narg:--model\r\narg:some-model\r\narg:--reasoning-effort\r\narg:low\r\narg:--allow-tool=write\r\ndir:"
    );
    assert!(output.contains(&expected), "{output:?}");
    assert_eq!(row["source"], "copilot");
    assert_eq!(row["previous_sessions"], json!([]));
    assert_eq!(row["workflow"]["step_id"], "implement");
    assert!(server.launched_rows().is_empty());
    assert_eq!(
        server.next_step_event(),
        session_changed(&id, &session_id),
        "the session the Terminal starts with"
    );
    server.expect_no_step_event();
}

/// A Takeover or a Reopen terminal resumes the step's own session: no
/// prompt, the step's model, effort and Permissions, the Terminal's session
/// the one asked for.
#[tokio::test]
async fn resuming_a_copilot_step_terminal_continues_its_session_with_no_prompt() {
    let server = Server::start_with_copilot(&fixture_script("args-dir-and-cat.sh")).await;

    let id = server
        .resume_step(
            Source::Copilot,
            "0b6f1c3e-8a4d-4f7e-9c21-5d3a7e9b1f40",
            step(StepSource::Copilot, Permissions::All),
        )
        .await;

    let mut ws = server.connect(&id).await;
    let output = read_until(&mut ws, &format!("dir:{}", server.project_root)).await;
    assert_eq!(
        output,
        format!(
            "arg:--session-id\r\narg:0b6f1c3e-8a4d-4f7e-9c21-5d3a7e9b1f40\r\narg:--model\r\narg:some-model\r\narg:--reasoning-effort\r\narg:low\r\narg:--allow-all\r\ndir:{}\r\n",
            server.project_root
        )
    );
    let row = server.terminal_row(&id).await;
    assert_eq!(
        row["current_session"],
        "0b6f1c3e-8a4d-4f7e-9c21-5d3a7e9b1f40"
    );
    assert_eq!(row["workflow"]["step_id"], "implement");
    assert!(server.launched_rows().is_empty());
}
