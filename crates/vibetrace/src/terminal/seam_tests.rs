//! The Terminal seam (spec #72): the real router served on a
//! `127.0.0.1:0` listener, a `tokio-tungstenite` client driving the
//! WebSocket, and a fake program (`fixtures/terminal/*.sh`, or `/bin/cat`)
//! standing in for the Source. `oneshot` cannot upgrade a WebSocket, hence
//! the real listener; plain HTTP calls still go through `oneshot` on the
//! same router, so both see the same Terminals.

use std::path::PathBuf;
use std::time::Duration;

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
    _temp: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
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
        let router = api::router(AppState {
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
        });
        tokio::spawn({
            let router = router.clone();
            async move {
                axum::serve(listener, router).await.unwrap();
            }
        });

        let mut server = Server {
            port,
            db_path,
            project_id: 0,
            project_root: String::new(),
            router,
            _temp: temp,
            _shutdown: shutdown_tx,
        };
        let (status, body) = server
            .post("/api/projects", json!({ "path": repo.to_str().unwrap() }))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        server.project_id = body["id"].as_i64().unwrap();
        server.project_root = body["root"].as_str().unwrap().to_string();
        server
    }

    async fn post(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        let response = self
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("host", format!("127.0.0.1:{}", self.port))
                    .header("authorization", format!("Bearer {TOKEN}"))
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        (status, body)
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
