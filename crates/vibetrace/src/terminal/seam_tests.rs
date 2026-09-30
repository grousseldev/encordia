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
use crate::terminal::{TerminalConfig, Terminals};
use crate::{archive, writer};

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
    _temp: tempfile::TempDir,
}

impl Server {
    async fn start(omp_program: &str, claude_program: &str) -> Server {
        let temp = tempfile::TempDir::new().unwrap();
        let db_path = temp.path().join("archive.db");
        let repo = std::fs::canonicalize(temp.path()).unwrap().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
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
        let state = AppState {
            db_path: std::sync::Arc::new(db_path.clone()),
            prices: None,
            changes: tokio::sync::broadcast::channel(16).0,
            shutdown: shutdown_rx,
            writer: request_tx,
            token: std::sync::Arc::new(TOKEN.to_string()),
            port,
            terminals: Terminals::start(TerminalConfig {
                claude_program: claude_program.to_string(),
                omp_program: omp_program.to_string(),
            }),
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

    /// The headers of a page of vibetrace's own: the token as a cookie
    /// and this server's origin.
    fn own_headers(&self) -> Vec<(&'static str, String)> {
        vec![
            ("cookie", format!("vibetrace_token={TOKEN}")),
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
async fn the_program_runs_in_the_launch_directory_with_a_terminal_type() {
    let server = Server::start(&fixture_script("env-and-cat.sh"), "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let mut ws = server.connect(&id).await;

    let output = read_until(&mut ws, &format!("PWD={}", server.project_root)).await;

    assert!(output.contains("TERM=xterm-256color"), "{output:?}");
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

    read_until(&mut ws, "bye").await;
    let Message::Text(control) = next_message(&mut ws).await else {
        panic!("the exit message follows the output");
    };
    let control: Value = serde_json::from_str(control.as_str()).unwrap();
    assert_eq!(control, json!({ "type": "exit", "exit_code": 3 }));

    let mut late = server.connect(&id).await;
    read_until(&mut late, "bye").await;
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

    read_until(&mut ws, "dying").await;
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
    read_until(&mut ws, "bye").await;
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

    let output = read_until(&mut ws, "arg:fix the $(bug); rm -rf").await;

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
    let output = read_until(&mut ws, "arg:back again").await;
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
    let output = read_until(&mut ws, "arg:opus").await;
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
async fn the_upgrade_needs_the_token_a_matching_origin_and_host() {
    let server = Server::start("/bin/cat", "/bin/cat").await;
    let id = server.launch("omp", json!({})).await;
    let origin = ("origin", format!("http://127.0.0.1:{}", server.port));
    let cookie = ("cookie", format!("vibetrace_token={TOKEN}"));

    // No token.
    let result = server.try_connect(&id, std::slice::from_ref(&origin)).await;
    assert_eq!(refused_with(result), StatusCode::UNAUTHORIZED);
    // A wrong token.
    let wrong = ("cookie", format!("vibetrace_token={}", "f".repeat(64)));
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
